//! The script effect: runs a script someone wrote, as an effect.
//!
//! A script is Rhai (a small language that looks like JavaScript and Rust) and can define either or
//! both of:
//!
//! * `fn draw(g, f)`: called once per frame with a canvas `g` to paint shapes on and a frame `f`
//!   (time, sound, settings, memory). The canvas keeps what was drawn, so `g.fade(0.9)` leaves trails.
//! * `fn pixel(x, y, f)`: called for every LED, at its position, and returns its colour.
//!
//! If a script has both, `pixel` wins. Everything is sealed in: there is no file, network, clock or
//! module access, `eval` is switched off, and a script that runs too long (an endless loop) is
//! stopped by an operation limit and a time check. A script that fails does not stop the lights or
//! the program: the effect goes dark (or stays on the last good version while the script is being
//! edited), and what went wrong is kept in the [`ScriptLibrary`] for the UI to show.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use rhai::packages::{BasicArrayPackage, BasicMapPackage, CorePackage, LogicPackage, MoreStringPackage, Package};
use rhai::{Array, CallFnOptions, Dynamic, Engine, EvalAltResult, ImmutableString, Scope, AST};

use crate::audio::{Levels, BANDS};
use crate::blend::BlendMode;
use crate::effects::{Effect, FrameCtx};
use crate::images::Assets;
use crate::params::{ParamKind, ParamSet, ParamSpec, ParamValue};
use crate::script::{parse_params, uses_sound};
use crate::script_canvas::{Color, Surface};
use crate::Rgb;

/// Sound older than this counts as silence.
const SOUND_MAX_AGE: Duration = Duration::from_millis(300);
/// Operations one call may run before it is stopped.
const MAX_OPERATIONS: u64 = 500_000;
/// A frame whose script work takes longer than this is reported as too slow.
const MAX_FRAME_TIME: Duration = Duration::from_millis(100);
/// What `remember` may hold.
const MAX_MEMORY_ENTRIES: usize = 64;

type R<T> = Result<T, Box<EvalAltResult>>;

// ---- what a script is told about ------------------------------------------------------

#[derive(Clone)]
struct Canvas(Arc<Mutex<Surface>>);

impl Canvas {
    fn surface(&self) -> MutexGuard<'_, Surface> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct FrameData {
    time: f32,
    dt: f32,
    width: f32,
    height: f32,
    levels: Levels,
    params: BTreeMap<String, Dynamic>,
}

/// The `f` a script is given.
#[derive(Clone)]
struct Frame {
    data: Arc<FrameData>,
    memory: Arc<Mutex<BTreeMap<String, Dynamic>>>,
}

// ---- the language ---------------------------------------------------------------------

static RANDOM: AtomicU64 = AtomicU64::new(0x2545_F491_4F6C_DD1D);

fn random() -> f64 {
    let mut x = RANDOM.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    RANDOM.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

fn hash(ix: i64, iy: i64) -> f64 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (iy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth value noise between 0 and 1.
fn noise(x: f64, y: f64) -> f64 {
    let clean = |v: f64| if v.is_finite() { v.clamp(-1e9, 1e9) } else { 0.0 };
    let (x, y) = (clean(x), clean(y));
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (x - fx, y - fy);
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let (u, v) = (smooth(tx), smooth(ty));
    let (ix, iy) = (fx as i64, fy as i64);
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    lerp(lerp(hash(ix, iy), hash(ix + 1, iy), u), lerp(hash(ix, iy + 1), hash(ix + 1, iy + 1), u), v)
}

/// A number from a script, whether it wrote `3` or `3.0`.
fn num(value: &Dynamic, what: &str) -> R<f64> {
    value
        .as_float()
        .or_else(|_| value.as_int().map(|i| i as f64))
        .map_err(|_| format!("{what} must be a number, but got a {}", value.type_name()).into())
}

fn num32(value: &Dynamic, what: &str) -> R<f32> {
    num(value, what).map(|n| n as f32)
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(build_engine)
}

fn build_engine() -> Engine {
    // Only what is needed: the language itself, comparisons, arrays, maps and text. No maths package
    // (the functions below accept whole numbers as well as decimals), no clock, no files.
    let mut engine = Engine::new_raw();
    engine.register_global_module(CorePackage::new().as_shared_module());
    engine.register_global_module(LogicPackage::new().as_shared_module());
    engine.register_global_module(BasicArrayPackage::new().as_shared_module());
    engine.register_global_module(BasicMapPackage::new().as_shared_module());
    engine.register_global_module(MoreStringPackage::new().as_shared_module());
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_call_levels(32);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_string_size(4096);
    engine.set_max_array_size(2048);
    engine.set_max_map_size(256);
    engine.disable_symbol("eval");
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});

    register_maths(&mut engine);
    register_colours(&mut engine);
    register_canvas(&mut engine);
    register_frame(&mut engine);
    engine
}

fn register_maths(engine: &mut Engine) {
    macro_rules! one {
        ($name:literal, $f:expr) => {
            engine.register_fn($name, |x: Dynamic| -> R<f64> { Ok(($f)(num(&x, concat!($name, "(x): x"))?)) });
        };
    }
    macro_rules! two {
        ($name:literal, $f:expr) => {
            engine.register_fn($name, |a: Dynamic, b: Dynamic| -> R<f64> {
                Ok(($f)(num(&a, concat!($name, ": the first number"))?, num(&b, concat!($name, ": the second number"))?))
            });
        };
    }
    one!("sin", f64::sin);
    one!("cos", f64::cos);
    one!("tan", f64::tan);
    one!("asin", f64::asin);
    one!("acos", f64::acos);
    one!("atan", f64::atan);
    one!("sqrt", f64::sqrt);
    one!("abs", f64::abs);
    one!("floor", f64::floor);
    one!("ceil", f64::ceil);
    one!("round", f64::round);
    one!("exp", f64::exp);
    one!("ln", f64::ln);
    one!("fract", f64::fract);
    one!("sign", |x: f64| if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    });
    one!("float", |x: f64| x);
    one!("radians", f64::to_radians);
    one!("degrees", f64::to_degrees);
    two!("atan2", f64::atan2);
    two!("pow", f64::powf);
    two!("min", f64::min);
    two!("max", f64::max);
    two!("hypot", f64::hypot);
    engine.register_fn("int", |x: Dynamic| -> R<i64> { Ok(num(&x, "int(x): x")?.trunc() as i64) });
    // Settings are decimals, but `for i in 0..count` wants whole numbers: let a range take either,
    // cutting decimals off, so a script does not need int() to loop a setting's number of times.
    engine.register_fn("..", |from: i64, to: f64| from..(to.trunc() as i64));
    engine.register_fn("..", |from: f64, to: i64| (from.trunc() as i64)..to);
    engine.register_fn("..", |from: f64, to: f64| (from.trunc() as i64)..(to.trunc() as i64));
    engine.register_fn("..=", |from: i64, to: f64| from..=(to.trunc() as i64));
    engine.register_fn("..=", |from: f64, to: i64| (from.trunc() as i64)..=to);
    engine.register_fn("..=", |from: f64, to: f64| (from.trunc() as i64)..=(to.trunc() as i64));
    engine.register_fn("PI", || std::f64::consts::PI);
    engine.register_fn("TAU", || std::f64::consts::TAU);
    engine.register_fn("clamp", |x: Dynamic, lo: Dynamic, hi: Dynamic| -> R<f64> {
        let (x, lo, hi) = (num(&x, "clamp: the value")?, num(&lo, "clamp: the lowest")?, num(&hi, "clamp: the highest")?);
        Ok(x.max(lo.min(hi)).min(hi.max(lo)))
    });
    engine.register_fn("lerp", |a: Dynamic, b: Dynamic, t: Dynamic| -> R<f64> {
        let (a, b, t) = (num(&a, "lerp: from")?, num(&b, "lerp: to")?, num(&t, "lerp: t")?);
        Ok(a + (b - a) * t)
    });
    engine.register_fn("smoothstep", |from: Dynamic, to: Dynamic, x: Dynamic| -> R<f64> {
        let (from, to, x) = (num(&from, "smoothstep: from")?, num(&to, "smoothstep: to")?, num(&x, "smoothstep: x")?);
        let t = if to == from {
            if x < from {
                0.0
            } else {
                1.0
            }
        } else {
            ((x - from) / (to - from)).clamp(0.0, 1.0)
        };
        Ok(t * t * (3.0 - 2.0 * t))
    });
    engine.register_fn("dist", |x1: Dynamic, y1: Dynamic, x2: Dynamic, y2: Dynamic| -> R<f64> {
        Ok((num(&x1, "dist: x1")? - num(&x2, "dist: x2")?).hypot(num(&y1, "dist: y1")? - num(&y2, "dist: y2")?))
    });
    engine.register_fn("noise", |x: Dynamic, y: Dynamic| -> R<f64> { Ok(noise(num(&x, "noise: x")?, num(&y, "noise: y")?)) });
    engine.register_fn("random", random);
    engine.register_fn("random_range", |lo: Dynamic, hi: Dynamic| -> R<f64> {
        let (lo, hi) = (num(&lo, "random_range: the lowest")?, num(&hi, "random_range: the highest")?);
        Ok(lo + (hi - lo) * random())
    });
}

fn register_colours(engine: &mut Engine) {
    engine.register_type_with_name::<Color>("Color");
    engine.register_fn("rgb", |r: Dynamic, g: Dynamic, b: Dynamic| -> R<Color> {
        Ok(Color::from_bytes(num32(&r, "rgb: red")?, num32(&g, "rgb: green")?, num32(&b, "rgb: blue")?, 1.0))
    });
    engine.register_fn("rgba", |r: Dynamic, g: Dynamic, b: Dynamic, a: Dynamic| -> R<Color> {
        Ok(Color::from_bytes(num32(&r, "rgba: red")?, num32(&g, "rgba: green")?, num32(&b, "rgba: blue")?, num32(&a, "rgba: alpha")?))
    });
    engine.register_fn("hsv", |h: Dynamic, s: Dynamic, v: Dynamic| -> R<Color> {
        Ok(Color::from_hsv(num32(&h, "hsv: hue")?, num32(&s, "hsv: saturation")?, num32(&v, "hsv: value")?, 1.0))
    });
    engine.register_fn("hsva", |h: Dynamic, s: Dynamic, v: Dynamic, a: Dynamic| -> R<Color> {
        Ok(Color::from_hsv(num32(&h, "hsva: hue")?, num32(&s, "hsva: saturation")?, num32(&v, "hsva: value")?, num32(&a, "hsva: alpha")?))
    });
    engine.register_fn("color", |text: ImmutableString| -> R<Color> {
        Color::from_hex(&text).ok_or_else(|| format!("color(\"{text}\"): not a colour like \"#ff8800\"").into())
    });
    engine.register_fn("mix", |a: Color, b: Color, t: Dynamic| -> R<Color> { Ok(a.mix(b, num32(&t, "mix: t")?)) });
    engine.register_fn("alpha", |c: Color, a: Dynamic| -> R<Color> { Ok(c.with_alpha(num32(&a, "alpha: the amount")?)) });
    engine.register_fn("dim", |c: Color, k: Dynamic| -> R<Color> { Ok(c.scaled(num32(&k, "dim: the amount")?)) });
    engine.register_get("r", |c: &mut Color| f64::from(c.r * 255.0));
    engine.register_get("g", |c: &mut Color| f64::from(c.g * 255.0));
    engine.register_get("b", |c: &mut Color| f64::from(c.b * 255.0));
    engine.register_get("a", |c: &mut Color| f64::from(c.a));
}

fn register_canvas(engine: &mut Engine) {
    engine.register_type_with_name::<Canvas>("Canvas");
    engine.register_get("width", |g: &mut Canvas| g.surface().width() as f64);
    engine.register_get("height", |g: &mut Canvas| g.surface().height() as f64);
    engine.register_fn("clear", |g: &mut Canvas, c: Color| g.surface().clear(c));
    engine.register_fn("fade", |g: &mut Canvas, k: Dynamic| -> R<()> {
        g.surface().fade(num32(&k, "fade: the amount")?);
        Ok(())
    });
    engine.register_fn("blend", |g: &mut Canvas, mode: ImmutableString| -> R<()> {
        let mode = match mode.as_str() {
            "normal" => BlendMode::Normal,
            "add" => BlendMode::Add,
            "multiply" => BlendMode::Multiply,
            "screen" => BlendMode::Screen,
            other => return Err(format!("blend(\"{other}\"): use \"normal\", \"add\", \"multiply\" or \"screen\"").into()),
        };
        g.surface().set_blend(mode);
        Ok(())
    });
    engine.register_fn("dot", |g: &mut Canvas, x: Dynamic, y: Dynamic, c: Color| -> R<()> {
        g.surface().dot(num32(&x, "dot: x")?, num32(&y, "dot: y")?, c);
        Ok(())
    });
    engine.register_fn("rect", |g: &mut Canvas, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, c: Color| -> R<()> {
        g.surface().rect(num32(&x, "rect: x")?, num32(&y, "rect: y")?, num32(&w, "rect: width")?, num32(&h, "rect: height")?, c);
        Ok(())
    });
    engine.register_fn("circle", |g: &mut Canvas, x: Dynamic, y: Dynamic, r: Dynamic, c: Color| -> R<()> {
        g.surface().circle(num32(&x, "circle: x")?, num32(&y, "circle: y")?, num32(&r, "circle: radius")?, c);
        Ok(())
    });
    engine.register_fn("ring", |g: &mut Canvas, x: Dynamic, y: Dynamic, r: Dynamic, thickness: Dynamic, c: Color| -> R<()> {
        g.surface().ring(
            num32(&x, "ring: x")?,
            num32(&y, "ring: y")?,
            num32(&r, "ring: radius")?,
            num32(&thickness, "ring: thickness")?,
            c,
        );
        Ok(())
    });
    engine.register_fn(
        "line",
        |g: &mut Canvas, x1: Dynamic, y1: Dynamic, x2: Dynamic, y2: Dynamic, thickness: Dynamic, c: Color| -> R<()> {
            g.surface().line(
                num32(&x1, "line: x1")?,
                num32(&y1, "line: y1")?,
                num32(&x2, "line: x2")?,
                num32(&y2, "line: y2")?,
                num32(&thickness, "line: thickness")?,
                c,
            );
            Ok(())
        },
    );
    engine.register_fn(
        "triangle",
        |g: &mut Canvas, x1: Dynamic, y1: Dynamic, x2: Dynamic, y2: Dynamic, x3: Dynamic, y3: Dynamic, c: Color| -> R<()> {
            g.surface().triangle(
                (num32(&x1, "triangle: x1")?, num32(&y1, "triangle: y1")?),
                (num32(&x2, "triangle: x2")?, num32(&y2, "triangle: y2")?),
                (num32(&x3, "triangle: x3")?, num32(&y3, "triangle: y3")?),
                c,
            );
            Ok(())
        },
    );
    engine.register_fn("glow", |g: &mut Canvas, x: Dynamic, y: Dynamic, r: Dynamic, c: Color| -> R<()> {
        g.surface().glow(num32(&x, "glow: x")?, num32(&y, "glow: y")?, num32(&r, "glow: radius")?, c);
        Ok(())
    });
    engine.register_fn(
        "gradient",
        |g: &mut Canvas, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, from: Color, to: Color, angle: Dynamic| -> R<()> {
            g.surface().gradient(
                num32(&x, "gradient: x")?,
                num32(&y, "gradient: y")?,
                num32(&w, "gradient: width")?,
                num32(&h, "gradient: height")?,
                (from, to),
                num32(&angle, "gradient: angle")?,
            );
            Ok(())
        },
    );
    engine.register_fn("at", |g: &mut Canvas, x: Dynamic, y: Dynamic| -> R<Color> {
        Ok(g.surface().at(num(&x, "at: x")?.floor() as i64, num(&y, "at: y")?.floor() as i64))
    });
}

fn register_frame(engine: &mut Engine) {
    engine.register_type_with_name::<Frame>("Frame");
    engine.register_get("time", |f: &mut Frame| f64::from(f.data.time));
    engine.register_get("dt", |f: &mut Frame| f64::from(f.data.dt));
    engine.register_get("width", |f: &mut Frame| f64::from(f.data.width));
    engine.register_get("height", |f: &mut Frame| f64::from(f.data.height));
    engine.register_get("level", |f: &mut Frame| f64::from(f.data.levels.level));
    engine.register_get("bass", |f: &mut Frame| f64::from(f.data.levels.bass));
    engine.register_get("mid", |f: &mut Frame| f64::from(f.data.levels.mid));
    engine.register_get("treble", |f: &mut Frame| f64::from(f.data.levels.treble));
    engine.register_get("beat", |f: &mut Frame| f64::from(f.data.levels.beat));
    engine.register_get("bands", |f: &mut Frame| -> Array { f.data.levels.bands.iter().map(|b| Dynamic::from(f64::from(*b))).collect() });
    engine.register_fn("band", |f: &mut Frame, i: Dynamic| -> R<f64> {
        let i = num(&i, "band: the number of the band")?.floor();
        Ok(if i < 0.0 || i >= BANDS as f64 { 0.0 } else { f64::from(f.data.levels.bands[i as usize]) })
    });
    engine.register_fn("param", |f: &mut Frame, name: ImmutableString| -> R<Dynamic> {
        f.data.params.get(name.as_str()).cloned().ok_or_else(|| {
            format!("this script has no setting called \"{name}\". Declare it with a line like: // @param {name} \"Label\" number 0 10 5")
                .into()
        })
    });
    engine.register_fn("remember", |f: &mut Frame, name: ImmutableString, value: Dynamic| -> R<()> {
        let mut memory = f.memory.lock().unwrap_or_else(|e| e.into_inner());
        if !memory.contains_key(name.as_str()) && memory.len() >= MAX_MEMORY_ENTRIES {
            return Err(format!("remember: a script can keep {MAX_MEMORY_ENTRIES} things at most").into());
        }
        memory.insert(name.to_string(), value);
        Ok(())
    });
    engine.register_fn("recall", |f: &mut Frame, name: ImmutableString, default: Dynamic| -> Dynamic {
        f.memory.lock().unwrap_or_else(|e| e.into_inner()).get(name.as_str()).cloned().unwrap_or(default)
    });
}

// ---- compiling and errors -------------------------------------------------------------

/// What is wrong with a script, with where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.line, self.column) {
            (Some(line), Some(column)) => write!(f, "line {line}, column {column}: {}", self.message),
            (Some(line), None) => write!(f, "line {line}: {}", self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl ScriptError {
    fn plain(message: impl Into<String>) -> Self {
        Self { message: message.into(), line: None, column: None }
    }

    fn at(message: String, position: rhai::Position) -> Self {
        Self { message, line: position.line(), column: position.position() }
    }

    fn from_run(error: &EvalAltResult) -> Self {
        let mut inner = error;
        while let EvalAltResult::ErrorInFunctionCall(_, _, deeper, _) = inner {
            inner = deeper;
        }
        let position = inner.position();
        let message = match inner {
            EvalAltResult::ErrorTooManyOperations(_) => "the script ran for too long in one go (an endless loop?)".to_string(),
            EvalAltResult::ErrorStackOverflow(_) => "the script calls itself too deeply".to_string(),
            other => {
                // Rhai ends its text with "(line 3, position 5)"; the position is reported on its own.
                let text = other.to_string();
                match text.rfind(" (line ") {
                    Some(at) if text.ends_with(')') => text[..at].to_string(),
                    _ => text,
                }
            }
        };
        Self::at(message, position)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptMode {
    /// `fn draw(g, f)`: paints shapes on a canvas, once a frame.
    Draw,
    /// `fn pixel(x, y, f)`: gives the colour of each LED.
    Pixel,
}

pub struct Compiled {
    ast: AST,
    mode: ScriptMode,
}

/// Compiles a script and finds out how it draws.
pub fn compile(source: &str) -> Result<Compiled, ScriptError> {
    let ast = engine().compile(source).map_err(|e| ScriptError::at(e.0.to_string(), e.1))?;
    let (mut draw, mut pixel) = (None, None);
    for f in ast.iter_functions() {
        match f.name {
            "draw" => draw = Some(f.params.len()),
            "pixel" => pixel = Some(f.params.len()),
            _ => {}
        }
    }
    let mode = match (draw, pixel) {
        (_, Some(3)) => ScriptMode::Pixel,
        (Some(2), None) => ScriptMode::Draw,
        (_, Some(n)) => return Err(ScriptError::plain(format!("pixel needs three parameters, like fn pixel(x, y, f), but it has {n}"))),
        (Some(n), None) => return Err(ScriptError::plain(format!("draw needs two parameters, like fn draw(g, f), but it has {n}"))),
        (None, None) => {
            return Err(ScriptError::plain(
                "the script needs a function draw(g, f) that paints shapes, or pixel(x, y, f) that gives the colour of an LED",
            ))
        }
    };
    Ok(Compiled { ast, mode })
}

/// What checking a script found.
#[derive(Clone, Debug)]
pub struct Check {
    pub mode: ScriptMode,
    /// The settings it declares.
    pub params: Vec<ParamSpec>,
    /// Lines of `// @param` that could not be used, in words.
    pub param_problems: Vec<String>,
    /// Whether it reads the sound.
    pub sound: bool,
}

/// Checks a script without running it: does it compile, what does it declare.
pub fn check(source: &str) -> Result<Check, ScriptError> {
    let compiled = compile(source)?;
    let (params, param_problems) = parse_params(source);
    Ok(Check { mode: compiled.mode, params, param_problems, sound: uses_sound(source) })
}

// ---- the effect -----------------------------------------------------------------------

fn dynamic_of(kind: &ParamKind, value: &ParamValue) -> Dynamic {
    match (kind, value) {
        (_, ParamValue::Bool(b)) => Dynamic::from(*b),
        (_, ParamValue::Number(n)) => Dynamic::from(*n),
        (ParamKind::Color, ParamValue::Text(hex)) => Dynamic::from(Color::from_hex(hex).unwrap_or(Color::new(0.0, 0.0, 0.0, 1.0))),
        (_, ParamValue::Text(text)) => Dynamic::from(ImmutableString::from(text.as_str())),
    }
}

pub struct ScriptFx {
    assets: Assets,
    /// The script this runs, and the library version it was loaded at.
    name: String,
    seen_version: u64,
    compiled: Option<Compiled>,
    compile_problem: Option<String>,
    /// The last problem this effect told the library about.
    reported: Option<String>,
    declared: Vec<ParamSpec>,
    specs_version: u64,
    wants_audio: bool,
    canvas: Canvas,
    memory: Arc<Mutex<BTreeMap<String, Dynamic>>>,
    frame: Option<Frame>,
    scope: RefCell<Scope<'static>>,
    /// Set when `pixel` fails or takes too long in a frame; the rest of that frame is dark.
    broken: Cell<bool>,
    /// What went wrong while the LEDs were read in per-LED mode (set from `color_at`, reported by the next frame).
    pixel_problem: RefCell<Option<String>>,
    pixel_started: Cell<Option<Instant>>,
}

impl ScriptFx {
    pub fn new(assets: Assets) -> Self {
        Self {
            assets,
            name: String::new(),
            seen_version: u64::MAX,
            compiled: None,
            compile_problem: None,
            reported: None,
            declared: Vec::new(),
            specs_version: 0,
            wants_audio: false,
            canvas: Canvas(Arc::new(Mutex::new(Surface::new(crate::CANVAS_WIDTH, crate::CANVAS_HEIGHT)))),
            memory: Arc::default(),
            frame: None,
            scope: RefCell::new(Scope::new()),
            broken: Cell::new(false),
            pixel_problem: RefCell::new(None),
            pixel_started: Cell::new(None),
        }
    }

    /// Loads (or reloads) the script this effect is set to.
    fn reload(&mut self, name: &str) {
        let changed_script = name != self.name;
        self.name = name.to_string();
        *self.pixel_problem.borrow_mut() = None; // it was about the old script
        if changed_script {
            self.compiled = None;
            self.declared.clear();
            self.compile_problem = None;
            self.wants_audio = false;
            self.memory.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.canvas.surface().clear(Color::new(0.0, 0.0, 0.0, 1.0));
        }
        let Some(source) = self.assets.scripts.get(name) else {
            // Gone (deleted): nothing to run.
            self.compiled = None;
            self.compile_problem = None;
            self.declared.clear();
            self.wants_audio = false;
            self.specs_version += 1;
            return;
        };
        match compile(&source) {
            Ok(compiled) => {
                let (declared, problems) = parse_params(&source);
                self.compile_problem = problems.into_iter().next();
                self.compiled = Some(compiled);
                self.declared = declared;
                self.wants_audio = uses_sound(&source);
                self.memory.lock().unwrap_or_else(|e| e.into_inner()).clear();
                self.canvas.surface().clear(Color::new(0.0, 0.0, 0.0, 1.0));
            }
            // A script that no longer compiles: keep running the last one that did, if any, so a typo
            // while editing does not blank the lights.
            Err(e) => self.compile_problem = Some(e.to_string()),
        }
        self.specs_version += 1;
    }

    fn tell_the_library(&mut self, running: Option<String>) {
        if self.name.is_empty() || self.assets.scripts.get(&self.name).is_none() {
            return;
        }
        let problem = running.or_else(|| self.compile_problem.clone());
        if problem != self.reported {
            self.assets.scripts.set_problem(&self.name, problem.clone());
            self.reported = problem;
        }
    }

    fn options() -> CallFnOptions<'static> {
        CallFnOptions::new().eval_ast(false).rewind_scope(true)
    }
}

impl Effect for ScriptFx {
    fn update(&mut self, ctx: &FrameCtx, p: &ParamSet) {
        let wanted = p.text("script");
        let version = self.assets.scripts.version();
        if wanted != self.name || version != self.seen_version {
            self.seen_version = version;
            self.reload(wanted);
        }

        // Every setting the script declares, at the value it has, or at its starting value if the
        // scene has not adopted it yet (the frame in which a script is first run or edited).
        let params = self
            .declared
            .iter()
            .map(|spec| (spec.property.clone(), dynamic_of(&spec.kind, p.get(&spec.property).unwrap_or(&spec.default))))
            .collect();
        let data = FrameData {
            time: ctx.t,
            dt: ctx.dt,
            width: ctx.width,
            height: ctx.height,
            levels: self.assets.audio.fresh(SOUND_MAX_AGE),
            params,
        };
        let frame = Frame { data: Arc::new(data), memory: self.memory.clone() };
        // What went wrong while the LEDs were read last frame (per-LED mode) is reported with this one.
        let carried = self.pixel_problem.borrow_mut().take();
        let mut draw_problem = None;
        self.broken.set(false);
        self.pixel_started.set(None);

        if let Some(compiled) = &self.compiled {
            if compiled.mode == ScriptMode::Draw {
                self.canvas.surface().set_blend(BlendMode::Normal);
                let started = Instant::now();
                let result = engine().call_fn_with_options::<Dynamic>(
                    Self::options(),
                    &mut self.scope.borrow_mut(),
                    &compiled.ast,
                    "draw",
                    (self.canvas.clone(), frame.clone()),
                );
                match result {
                    Err(e) => draw_problem = Some(ScriptError::from_run(&e).to_string()),
                    Ok(_) if started.elapsed() > MAX_FRAME_TIME => {
                        draw_problem = Some(format!("draw took {} ms; a frame should take a few", started.elapsed().as_millis()));
                    }
                    Ok(_) => {}
                }
            }
        }
        self.frame = Some(frame);
        self.tell_the_library(draw_problem.or(carried));
    }

    fn color_at(&self, x: u32, y: u32) -> Rgb {
        let (Some(compiled), Some(frame)) = (&self.compiled, &self.frame) else { return Rgb::BLACK };
        match compiled.mode {
            ScriptMode::Draw => self.canvas.surface().rgb_at(x, y),
            ScriptMode::Pixel => {
                if self.broken.get() {
                    return Rgb::BLACK;
                }
                let started = self.pixel_started.get().unwrap_or_else(|| {
                    let now = Instant::now();
                    self.pixel_started.set(Some(now));
                    now
                });
                if started.elapsed() > MAX_FRAME_TIME {
                    self.broken.set(true);
                    *self.pixel_problem.borrow_mut() =
                        Some("pixel took too long: the LEDs of one frame need more than 100 ms. Make it simpler".to_string());
                    return Rgb::BLACK;
                }
                let result = engine().call_fn_with_options::<Dynamic>(
                    Self::options(),
                    &mut self.scope.borrow_mut(),
                    &compiled.ast,
                    "pixel",
                    (f64::from(x), f64::from(y), frame.clone()),
                );
                match result.map(|v| v.try_cast::<Color>()) {
                    Ok(Some(c)) => c.to_rgb(),
                    Ok(None) => {
                        self.broken.set(true);
                        *self.pixel_problem.borrow_mut() =
                            Some("pixel must return a colour, made with rgb(), hsv() or color()".to_string());
                        Rgb::BLACK
                    }
                    Err(e) => {
                        self.broken.set(true);
                        *self.pixel_problem.borrow_mut() = Some(ScriptError::from_run(&e).to_string());
                        Rgb::BLACK
                    }
                }
            }
        }
    }

    fn dynamic_specs(&self) -> Option<(u64, Vec<ParamSpec>)> {
        let mut specs = vec![ParamSpec::script("script", "Script")];
        specs.extend(self.declared.iter().cloned());
        Some((self.specs_version, specs))
    }

    fn wants_audio(&self) -> bool {
        self.compiled.is_some() && self.wants_audio
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Levels;
    use crate::script::EXAMPLES;
    use crate::{LayerSpec, Scene, SceneDevice};

    fn ctx(t: f32, dt: f32) -> FrameCtx {
        FrameCtx { t, dt, width: 320.0, height: 200.0 }
    }

    fn adopt(fx: &ScriptFx, params: &mut ParamSet) {
        if let Some((_, specs)) = fx.dynamic_specs() {
            params.replace_specs(specs);
        }
    }

    /// An effect running `source`, with the settings the script declares adopted, after one frame.
    fn run(source: &str) -> (ScriptFx, ParamSet, Assets) {
        let assets = Assets::default();
        assets.scripts.insert("test", source).unwrap();
        let mut params = ParamSet::new(vec![ParamSpec::script("script", "Script")]);
        params.set("script", &ParamValue::Text("test".into())).unwrap();
        let mut fx = ScriptFx::new(assets.clone());
        fx.update(&ctx(0.0, 0.016), &params);
        adopt(&fx, &mut params);
        fx.update(&ctx(0.0, 0.016), &params);
        (fx, params, assets)
    }

    fn step(fx: &mut ScriptFx, params: &ParamSet, t: f32) {
        fx.update(&ctx(t, 1.0 / 60.0), params);
    }

    fn at(fx: &ScriptFx, x: u32, y: u32) -> Rgb {
        fx.color_at(x, y)
    }

    fn problem(assets: &Assets) -> Option<String> {
        assets.scripts.problem("test")
    }

    // ---- compiling ------------------------------------------------------------------

    #[test]
    fn a_script_is_draw_or_pixel_and_pixel_wins_when_there_are_both() {
        assert_eq!(check("fn draw(g, f) { }").unwrap().mode, ScriptMode::Draw);
        assert_eq!(check("fn pixel(x, y, f) { rgb(0, 0, 0) }").unwrap().mode, ScriptMode::Pixel);
        assert_eq!(check("fn draw(g, f) { }\nfn pixel(x, y, f) { rgb(1, 2, 3) }").unwrap().mode, ScriptMode::Pixel);
        let info = check("// @param a \"A\" bool true\nfn draw(g, f) { let v = f.bass; }").unwrap();
        assert_eq!((info.params.len(), info.sound, info.param_problems.len()), (1, true, 0));
        assert!(!check("fn draw(g, f) { }").unwrap().sound);
    }

    #[test]
    fn mistakes_are_reported_with_where_they_are() {
        let e = check("fn draw(g, f) {\n  let x = ;\n}").unwrap_err();
        assert_eq!(e.line, Some(2), "{e}");
        assert!(e.column.is_some() && e.to_string().starts_with("line 2, column "), "{e}");
        assert!(!e.message.contains("(line"), "the position is reported on its own: {}", e.message);

        let e = check("let x = 1;").unwrap_err();
        assert!(e.message.contains("needs a function draw(g, f)") && e.line.is_none(), "{e}");
        assert!(check("fn draw(g) { }").unwrap_err().message.contains("draw needs two parameters"));
        assert!(check("fn pixel(x, y) { rgb(0,0,0) }").unwrap_err().message.contains("pixel needs three parameters"));
        assert!(
            check("fn pixel(x, y) { rgb(0,0,0) }\nfn draw(g, f) { }").unwrap_err().message.contains("pixel needs three"),
            "a wrong pixel is not hidden by a good draw"
        );
    }

    // ---- the sandbox ----------------------------------------------------------------

    #[test]
    fn an_endless_loop_is_stopped_and_reported_not_run_for_ever() {
        let began = Instant::now();
        let (fx, _, assets) = run("fn draw(g, f) { loop { } }");
        assert!(began.elapsed() < Duration::from_secs(5), "took {:?}", began.elapsed());
        let why = problem(&assets).expect("the problem is reported");
        assert!(why.contains("ran for too long"), "{why}");
        assert_eq!(at(&fx, 10, 10), Rgb::BLACK, "and the lights are dark, not stuck");
    }

    #[test]
    fn a_script_cannot_eat_memory_or_the_stack() {
        let (_, _, assets) = run("fn draw(g, f) { let a = []; loop { a.push(1); } }");
        assert!(problem(&assets).is_some(), "an endless array is stopped");
        let (_, _, assets) = run("fn deeper(n) { deeper(n + 1) }\nfn draw(g, f) { deeper(0); }");
        let why = problem(&assets).expect("endless recursion is stopped");
        assert!(why.contains("too deeply") || why.contains("overflow") || why.contains("depth"), "{why}");
        let (_, _, assets) = run("fn draw(g, f) { let s = \"x\"; loop { s += s; } }");
        assert!(problem(&assets).is_some(), "an endlessly growing string is stopped");
    }

    #[test]
    fn a_script_cannot_reach_outside() {
        for (what, source) in [
            ("import", "import \"other\" as o;\nfn draw(g, f) { }"),
            ("eval", "fn draw(g, f) { eval(\"1 + 1\"); }"),
            ("a clock", "fn draw(g, f) { let t = timestamp(); }"),
            ("a file", "fn draw(g, f) { open(\"/etc/passwd\"); }"),
        ] {
            let (_, _, assets) = run(source);
            assert!(problem(&assets).is_some(), "{what} must not work");
        }
        // print is allowed but goes nowhere.
        let (fx, _, assets) = run("fn draw(g, f) { print(\"hello\"); debug(\"x\"); g.clear(rgb(9, 9, 9)); }");
        assert_eq!(problem(&assets), None);
        assert_eq!(at(&fx, 1, 1), Rgb::new(9, 9, 9));
    }

    // ---- the language ---------------------------------------------------------------

    #[test]
    fn whole_numbers_and_decimals_mix_freely() {
        let (fx, _, assets) = run("fn pixel(x, y, f) {
                let a = 1 + 2.5;            // whole plus decimal
                let b = 3 * 0.5;
                let c = 7 / 2;              // whole division stays whole in Rhai
                let d = sin(1) + sin(1.0) + cos(0) + sqrt(4) + abs(-2) + floor(2.7) + ceil(2.1) + round(2.5);
                let e = min(1, 2.5) + max(0.5, 1) + clamp(5, 0, 1) + lerp(0, 10, 0.5) + pow(2, 3) + atan2(1, 1) + hypot(3, 4);
                let h = int(2.9) + int(-2.9) + float(2) + fract(2.25) + sign(-3) + smoothstep(0, 1, 0.5);
                let s = 0;
                for i in 0..4 { s += i; }
                rgb(a * 10, b * 10, (c + d + e + h + s) % 255)
            }");
        assert_eq!(problem(&assets), None, "{:?}", problem(&assets));
        let c = at(&fx, 0, 0);
        assert_eq!((c.r, c.g), (35, 15), "1+2.5 = 3.5 and 3*0.5 = 1.5, each times ten");
    }

    #[test]
    fn a_range_can_end_at_a_decimal_such_as_a_setting() {
        let (fx, _, assets) = run("fn pixel(x, y, f) {
                let n = 0;
                for i in 0..3.9 { n += 1; }        // 0, 1, 2
                for i in 0..=2.0 { n += 10; }      // 0, 1, 2
                let m = 0;
                for i in 1.5..4 { m += 1; }        // 1, 2, 3
                rgb(n, m, 0)
            }");
        assert_eq!(problem(&assets), None, "{:?}", problem(&assets));
        assert_eq!(at(&fx, 0, 0), Rgb::new(33, 3, 0));
    }

    #[test]
    fn colours_can_be_made_mixed_and_taken_apart() {
        let colour = |expr: &str| {
            let (fx, _, assets) = run(&format!("fn pixel(x, y, f) {{ {expr} }}"));
            assert_eq!(problem(&assets), None, "{expr}: {:?}", problem(&assets));
            at(&fx, 0, 0)
        };
        assert_eq!(colour("rgb(10, 20, 30)"), Rgb::new(10, 20, 30));
        assert_eq!(colour("rgb(10.4, 20.6, 30)"), Rgb::new(10, 21, 30));
        assert_eq!(colour("color(\"#0a141e\")"), Rgb::new(10, 20, 30));
        assert_eq!(colour("hsv(0, 1, 1)"), Rgb::new(255, 0, 0));
        assert_eq!(colour("hsv(480, 1, 1)"), Rgb::new(0, 255, 0), "hue wraps");
        assert_eq!(colour("hsva(120, 1, 1, 0.5)"), Rgb::new(0, 255, 0));
        assert_eq!(colour("mix(rgb(255, 0, 0), rgb(0, 0, 255), 0.5)"), Rgb::new(128, 0, 128));
        assert_eq!(colour("rgb(255, 0, 0).dim(0.5)"), Rgb::new(128, 0, 0));
        assert_eq!(colour("rgba(1, 2, 3, 0.5).alpha(1.0)"), Rgb::new(1, 2, 3));
        assert_eq!(colour("let c = rgb(10, 20, 30); rgb(c.g, c.b, c.r)"), Rgb::new(20, 30, 10));
        assert_eq!(colour("rgb(999, -5, 0)"), Rgb::new(255, 0, 0), "out of range is clamped");
    }

    #[test]
    fn noise_and_random_are_in_range_and_noise_is_smooth() {
        let (fx, _, assets) = run("fn pixel(x, y, f) {
                let n = noise(x * 0.01, y * 0.01);
                let r = random();
                let q = random_range(5, 10);
                if n < 0.0 || n > 1.0 || r < 0.0 || r >= 1.0 || q < 5.0 || q > 10.0 { rgb(255, 0, 0) } else { rgb(0, 255, 0) }
            }");
        assert_eq!(problem(&assets), None);
        for (x, y) in [(0, 0), (50, 20), (319, 199), (160, 100)] {
            assert_eq!(at(&fx, x, y), Rgb::new(0, 255, 0), "({x}, {y})");
        }
        assert!((noise(1.5, 2.5) - noise(1.5001, 2.5)).abs() < 0.01, "nearby points have nearby values");
        assert_eq!(noise(3.0, 4.0), noise(3.0, 4.0));
        assert!(noise(f64::NAN, f64::INFINITY).is_finite());
        assert!((0.0..=1.0).contains(&noise(-1234.5, 99999.5)));
    }

    #[test]
    fn nonsense_arguments_give_a_plain_error_naming_the_function() {
        for (call, expect) in [
            ("g.rect(1, 2, 3)", "rect"),
            ("g.circle(\"x\", 1, 2, rgb(1,1,1))", "circle: x must be a number"),
            ("rgb(\"a\", 1, 2)", "rgb: red"),
            ("sin(\"s\")", "sin"),
            ("g.blend(\"dodge\")", "use \"normal\""),
            ("color(\"banana\")", "not a colour"),
        ] {
            let (_, _, assets) = run(&format!("fn draw(g, f) {{ {call}; }}"));
            let why = problem(&assets).unwrap_or_else(|| panic!("{call} should fail"));
            assert!(why.contains(expect), "{call}: {why}");
        }
    }

    // ---- drawing --------------------------------------------------------------------

    #[test]
    fn draw_paints_a_canvas_that_the_leds_read() {
        let (fx, _, assets) =
            run("fn draw(g, f) { g.clear(rgb(0, 0, 255)); g.circle(160, 100, 20, rgb(255, 0, 0)); g.rect(0, 0, 10, 10, rgb(0, 255, 0)); }");
        assert_eq!(problem(&assets), None);
        assert_eq!(at(&fx, 160, 100), Rgb::new(255, 0, 0));
        assert_eq!(at(&fx, 5, 5), Rgb::new(0, 255, 0));
        assert_eq!(at(&fx, 300, 190), Rgb::new(0, 0, 255));
        assert_eq!(at(&fx, 9999, 9999), Rgb::new(0, 0, 255), "past the edge reads the edge, never panics");
    }

    #[test]
    fn the_canvas_keeps_what_was_drawn_so_a_fade_leaves_trails() {
        let (mut fx, params, _) = run("fn draw(g, f) { g.fade(0.5); if f.time < 0.01 { g.rect(0, 0, 320, 200, rgb(200, 0, 0)); } }");
        let first = at(&fx, 100, 100).r;
        assert!(first > 0 && first <= 200, "{first}");
        step(&mut fx, &params, 1.0);
        let second = at(&fx, 100, 100).r;
        assert!(second < first && second > 0, "half as bright a frame later, not gone: {first} then {second}");
        for i in 0..20 {
            step(&mut fx, &params, 1.0 + i as f32);
        }
        assert!(at(&fx, 100, 100).r < second);
    }

    #[test]
    fn blend_modes_work_from_a_script_and_are_reset_every_frame() {
        let (mut fx, params, assets) =
            run("fn draw(g, f) { g.clear(rgb(100, 0, 0)); g.blend(\"add\"); g.rect(0, 0, 320, 200, rgb(100, 50, 0)); }");
        assert_eq!(problem(&assets), None);
        assert_eq!(at(&fx, 10, 10), Rgb::new(200, 50, 0));
        // The next frame starts normal again: the clear is not affected by last frame's "add".
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 10, 10), Rgb::new(200, 50, 0));
    }

    #[test]
    fn every_shape_can_be_drawn_and_read_back() {
        let (fx, _, assets) = run("fn draw(g, f) {
                g.clear(rgb(0, 0, 0));
                g.ring(60, 60, 20, 4, rgb(255, 0, 0));
                g.line(100, 20, 180, 20, 4, rgb(0, 255, 0));
                g.triangle(200, 20, 260, 20, 200, 80, rgb(0, 0, 255));
                g.glow(60, 150, 30, rgb(255, 255, 255));
                g.gradient(120, 120, 100, 40, rgb(255, 0, 0), rgb(0, 0, 255), 0);
                g.dot(300, 190, rgb(255, 255, 0));
                let probe = g.at(300, 190);
                g.dot(301, 190, probe);
                if g.width != 320.0 || g.height != 200.0 { g.clear(rgb(255, 0, 255)); }
            }");
        assert_eq!(problem(&assets), None, "{:?}", problem(&assets));
        assert_eq!(at(&fx, 60, 60), Rgb::BLACK, "the middle of a ring is empty");
        assert!(at(&fx, 80, 60).r > 100 || at(&fx, 79, 60).r > 100, "the ring");
        assert!(at(&fx, 140, 20).g > 200, "the line");
        assert!(at(&fx, 205, 25).b > 200, "the triangle");
        assert!(at(&fx, 60, 150).r > 200 && at(&fx, 60, 150).b > 200, "the glow");
        assert!(at(&fx, 122, 140).r > 200 && at(&fx, 218, 140).b > 200, "the gradient");
        assert_eq!(at(&fx, 300, 190), Rgb::new(255, 255, 0));
        assert_eq!(at(&fx, 301, 190), Rgb::new(255, 255, 0), "at() reads back what was drawn");
    }

    // ---- per LED --------------------------------------------------------------------

    #[test]
    fn pixel_is_asked_for_each_led_at_its_position_with_the_time() {
        let (mut fx, params, assets) = run("fn pixel(x, y, f) { rgb(x * 0.5, y, f.time * 10.0) }");
        assert_eq!(problem(&assets), None);
        fx.update(&ctx(2.0, 0.016), &params);
        assert_eq!(at(&fx, 100, 50), Rgb::new(50, 50, 20));
        assert_eq!(at(&fx, 0, 0), Rgb::new(0, 0, 20));
        fx.update(&ctx(3.0, 0.016), &params);
        assert_eq!(at(&fx, 100, 50), Rgb::new(50, 50, 30));
    }

    #[test]
    fn the_frame_says_how_big_the_canvas_is() {
        let (fx, _, _) = run("fn pixel(x, y, f) { rgb(f.width / 2, f.height, f.dt * 1000.0) }");
        assert_eq!(at(&fx, 0, 0), Rgb::new(160, 200, 16));
    }

    #[test]
    fn a_pixel_script_that_returns_a_colour_for_every_led_is_fast_enough() {
        let (fx, _, assets) = run("fn pixel(x, y, f) { hsv(x + y + f.time * 30.0, 1.0, 0.5 + 0.5 * sin(x * 0.1)) }");
        let began = Instant::now();
        for led in 0..2000u32 {
            let _ = at(&fx, led % 320, led % 200);
        }
        assert_eq!(problem(&assets), None);
        assert!(began.elapsed() < Duration::from_secs(2), "2000 LEDs took {:?} even in a debug build", began.elapsed());
    }

    // ---- sound ----------------------------------------------------------------------

    #[test]
    fn a_script_can_read_the_sound() {
        let (mut fx, params, assets) = run("fn pixel(x, y, f) { rgb(f.bass * 255.0, f.level * 255.0, f.band(2) * 255.0 + f.bands.len()) }");
        assert!(fx.wants_audio(), "it says it needs the sound");
        let mut bands = [0.0; BANDS];
        bands[2] = 0.5;
        assets.audio.set(Levels { level: 0.5, bass: 1.0, bands, ..Levels::default() });
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 0, 0), Rgb::new(255, 128, 144), "bass, level, band 2 (128) plus the 16 bands it has");
        let (mut quiet, params, _) = run("fn pixel(x, y, f) { rgb(f.bass * 255.0, f.band(99) * 255.0, f.band(-1) * 255.0) }");
        step(&mut quiet, &params, 1.0);
        assert_eq!(at(&quiet, 0, 0), Rgb::BLACK, "no sound, and a band that does not exist, both read zero");
    }

    #[test]
    fn a_script_only_asks_for_the_sound_if_it_uses_it() {
        let (silent, _, _) = run("// f.bass would be the bass\nfn draw(g, f) { g.clear(rgb(1, 2, 3)); }");
        assert!(!silent.wants_audio());
        let (loud, _, _) = run("fn draw(g, f) { g.clear(rgb(f.beat * 255.0, 0, 0)); }");
        assert!(loud.wants_audio());
        let (broken, _, _) = run("fn draw(g, f) { f.bass + }");
        assert!(!broken.wants_audio(), "a script that does not compile is not listening");
    }

    // ---- settings -------------------------------------------------------------------

    const SETTINGS: &str = "// @param speed \"Speed\" number 0 10 3
// @param tint \"Tint\" color #ff0000
// @param on \"On\" bool true
// @param mode \"Mode\" list a|b|c a
fn pixel(x, y, f) {
    if f.param(\"on\") && f.param(\"mode\") == \"a\" { f.param(\"tint\").dim(f.param(\"speed\") / 10.0) } else { rgb(0, 0, 0) }
}";

    #[test]
    fn declared_settings_appear_and_their_values_reach_the_script() {
        let (mut fx, mut params, assets) = run(SETTINGS);
        assert_eq!(problem(&assets), None);
        let names: Vec<String> = fx.dynamic_specs().unwrap().1.iter().map(|s| s.property.clone()).collect();
        assert_eq!(names, vec!["script", "speed", "tint", "on", "mode"]);
        assert_eq!(at(&fx, 0, 0), Rgb::new(77, 0, 0), "the starting values: red at 3 / 10");
        params.set("speed", &ParamValue::Number(10.0)).unwrap();
        params.set("tint", &ParamValue::Text("#0000ff".into())).unwrap();
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 0, 0), Rgb::new(0, 0, 255));
        params.set("mode", &ParamValue::Text("b".into())).unwrap();
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 0, 0), Rgb::BLACK);
        params.set("mode", &ParamValue::Text("a".into())).unwrap();
        params.set("on", &ParamValue::Bool(false)).unwrap();
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 0, 0), Rgb::BLACK);
    }

    #[test]
    fn asking_for_a_setting_that_is_not_declared_says_how_to_declare_it() {
        let (_, _, assets) = run("fn draw(g, f) { let v = f.param(\"speed\"); }");
        let why = problem(&assets).expect("an error");
        assert!(why.contains("no setting called \"speed\"") && why.contains("// @param speed"), "{why}");
    }

    #[test]
    fn editing_the_declared_settings_changes_them_and_keeps_values_that_still_fit() {
        let assets = Assets::default();
        assets.scripts.insert("test", "// @param a \"A\" number 0 10 1\n// @param b \"B\" number 0 10 2\nfn draw(g, f) { }").unwrap();
        let mut scene = Scene::with_assets(assets.clone());
        let id = scene.layers()[0].id();
        scene.set_layer_effect(id, "script").unwrap();
        assert_eq!(scene.layer(id).unwrap().params().specs().len(), 1, "just the script chooser until one is chosen");
        scene.set_layer_param(id, "script", &ParamValue::Text("test".into())).unwrap();
        let specs = |s: &Scene| s.layer(id).unwrap().params().specs().iter().map(|p| p.property.clone()).collect::<Vec<_>>();
        assert_eq!(specs(&scene), vec!["script", "a", "b"], "the settings are there at once, not a frame later");
        scene.set_layer_param(id, "a", &ParamValue::Number(7.0)).unwrap();

        assets.scripts.insert("test", "// @param a \"A\" number 0 10 1\n// @param c \"C\" bool true\nfn draw(g, f) { }").unwrap();
        assert!(scene.update(0.0, 0.016), "the scene says the settings changed");
        assert_eq!(specs(&scene), vec!["script", "a", "c"]);
        assert_eq!(scene.layer(id).unwrap().params().num("a"), 7.0, "a kept its value");
        assert!(!scene.update(0.0, 0.016), "and a quiet frame says nothing changed");
    }

    #[test]
    fn saved_layers_with_a_script_get_their_settings_back() {
        let assets = Assets::default();
        assets.scripts.insert("test", SETTINGS).unwrap();
        let mut scene = Scene::with_assets(assets);
        let warnings = scene
            .set_layers(vec![LayerSpec {
                name: "Mine".into(),
                enabled: true,
                effect: "script".into(),
                // The settings come before the script in the saved list; the script must still go first.
                params: vec![
                    ("speed".into(), ParamValue::Number(9.0)),
                    ("tint".into(), ParamValue::Text("#00ff00".into())),
                    ("script".into(), ParamValue::Text("test".into())),
                ],
                blend: crate::BlendMode::Normal,
                opacity: 1.0,
                targets: vec![],
            }])
            .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let layer = &scene.layers()[0];
        assert_eq!((layer.params().num("speed"), layer.params().color("tint")), (9.0, Rgb::new(0, 255, 0)));
        // A setting the script no longer declares is skipped with a word about it, not a failure.
        let warnings = scene
            .set_layers(vec![LayerSpec {
                name: "Old".into(),
                enabled: true,
                effect: "script".into(),
                params: vec![("script".into(), ParamValue::Text("test".into())), ("gone".into(), ParamValue::Number(1.0))],
                blend: crate::BlendMode::Normal,
                opacity: 1.0,
                targets: vec![],
            }])
            .unwrap();
        assert_eq!(warnings.len(), 1);
    }

    // ---- memory ---------------------------------------------------------------------

    #[test]
    fn a_script_can_remember_things_from_one_frame_to_the_next() {
        let (mut fx, params, assets) = run("fn pixel(x, y, f) { let n = f.recall(\"n\", 0); rgb(n, 0, 0) }\n");
        assert_eq!(at(&fx, 0, 0), Rgb::BLACK);
        let _ = assets;
        // Counting needs a draw function that writes memory.
        let (mut counter, params2, _) =
            run("fn draw(g, f) { let n = f.recall(\"n\", 0); f.remember(\"n\", n + 10); g.clear(rgb(n, 0, 0)); }");
        for i in 1..=3 {
            step(&mut counter, &params2, i as f32);
        }
        assert_eq!(
            at(&counter, 0, 0).r,
            40,
            "0, 10, 20, then 30 more were added before the 4th clear: the 4th frame saw 30 + the first two"
        );
        let _ = (&mut fx, &params);
    }

    #[test]
    fn memory_starts_again_when_the_script_is_edited() {
        let (mut fx, params, assets) =
            run("fn draw(g, f) { let n = f.recall(\"n\", 0); f.remember(\"n\", n + 10); g.clear(rgb(n, 0, 0)); }");
        for i in 1..=5 {
            step(&mut fx, &params, i as f32);
        }
        assert!(at(&fx, 0, 0).r >= 50);
        assets
            .scripts
            .insert("test", "fn draw(g, f) { let n = f.recall(\"n\", 0); f.remember(\"n\", n + 1); g.clear(rgb(n, 0, 0)); }")
            .unwrap();
        step(&mut fx, &params, 9.0);
        assert!(at(&fx, 0, 0).r <= 1, "a fresh start, got {}", at(&fx, 0, 0).r);
    }

    #[test]
    fn what_a_script_remembers_is_limited() {
        let (_, _, assets) = run("fn draw(g, f) { for i in 0..100 { f.remember(`k${i}`, i); } }");
        let why = problem(&assets).expect("an error");
        assert!(why.contains("64 things at most"), "{why}");
    }

    // ---- errors and live editing ----------------------------------------------------

    #[test]
    fn a_failing_script_goes_dark_says_why_and_recovers_when_fixed() {
        let (mut fx, params, assets) = run("fn draw(g, f) { g.clear(rgb(255, 0, 0)); g.rect(1, 2, 3); }");
        let why = problem(&assets).expect("an error");
        assert!(why.starts_with("line 1, column ") && why.contains("rect"), "{why}");
        step(&mut fx, &params, 1.0);
        assert_eq!(problem(&assets).as_deref(), Some(why.as_str()), "the same problem again is still the one problem");
        assets.scripts.insert("test", "fn draw(g, f) { g.clear(rgb(0, 255, 0)); }").unwrap();
        step(&mut fx, &params, 2.0);
        assert_eq!(problem(&assets), None, "fixed");
        assert_eq!(at(&fx, 5, 5), Rgb::new(0, 255, 0));
    }

    #[test]
    fn a_typo_while_editing_keeps_the_last_good_version_running() {
        let (mut fx, params, assets) = run("fn draw(g, f) { g.clear(rgb(255, 0, 0)); }");
        assert_eq!(at(&fx, 5, 5), Rgb::new(255, 0, 0));
        assets.scripts.insert("test", "fn draw(g, f) { g.clear(rgb(0, 255, 0) }").unwrap();
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 5, 5), Rgb::new(255, 0, 0), "still the last good one");
        let why = problem(&assets).expect("the typo is reported");
        assert!(why.starts_with("line 1"), "{why}");
        assets.scripts.insert("test", "fn draw(g, f) { g.clear(rgb(0, 0, 255)); }").unwrap();
        step(&mut fx, &params, 2.0);
        assert_eq!((at(&fx, 5, 5), problem(&assets)), (Rgb::new(0, 0, 255), None));
    }

    #[test]
    fn a_script_that_does_not_compile_from_the_start_is_dark_and_says_why() {
        let (fx, _, assets) = run("fn draw(g, f) { let = }");
        assert_eq!(at(&fx, 5, 5), Rgb::BLACK);
        assert!(problem(&assets).is_some());
    }

    #[test]
    fn a_pixel_script_that_fails_for_an_led_blanks_the_frame_and_reports_it() {
        let (mut fx, params, assets) = run("fn pixel(x, y, f) { if x > 100.0 { nonsense(x) } else { rgb(9, 9, 9) } }");
        assert_eq!(at(&fx, 50, 0), Rgb::new(9, 9, 9));
        assert_eq!(at(&fx, 200, 0), Rgb::BLACK, "the failing LED");
        assert_eq!(at(&fx, 50, 0), Rgb::BLACK, "and the rest of that frame, so one error is not 240 errors");
        step(&mut fx, &params, 1.0);
        assert!(problem(&assets).unwrap().contains("nonsense"), "{:?}", problem(&assets));
        assert_eq!(at(&fx, 50, 0), Rgb::new(9, 9, 9), "next frame it tries again");
    }

    #[test]
    fn pixel_must_return_a_colour() {
        let (mut fx, params, assets) = run("fn pixel(x, y, f) { 5 }");
        assert_eq!(at(&fx, 0, 0), Rgb::BLACK);
        step(&mut fx, &params, 1.0);
        assert!(problem(&assets).unwrap().contains("must return a colour"));
    }

    #[test]
    fn a_script_that_is_not_there_is_dark_and_deleting_one_while_it_runs_is_safe() {
        let assets = Assets::default();
        let mut params = ParamSet::new(vec![ParamSpec::script("script", "Script")]);
        params.set("script", &ParamValue::Text("nothing here".into())).unwrap();
        let mut fx = ScriptFx::new(assets.clone());
        fx.update(&ctx(0.0, 0.016), &params);
        assert_eq!(at(&fx, 1, 1), Rgb::BLACK);

        let (mut fx, params, assets) = run("fn draw(g, f) { g.clear(rgb(9, 9, 9)); }");
        assert_eq!(at(&fx, 1, 1), Rgb::new(9, 9, 9));
        assert!(assets.scripts.remove("test"));
        step(&mut fx, &params, 1.0);
        assert_eq!(at(&fx, 1, 1), Rgb::BLACK, "deleted: dark");
        assert!(fx.dynamic_specs().unwrap().1.len() == 1, "and its settings are gone");
    }

    #[test]
    fn two_effects_running_the_same_script_do_not_fight_over_the_problem() {
        let assets = Assets::default();
        assets.scripts.insert("test", "fn draw(g, f) { if f.time > 5.0 { nonsense(); } }").unwrap();
        let mut params = ParamSet::new(vec![ParamSpec::script("script", "Script")]);
        params.set("script", &ParamValue::Text("test".into())).unwrap();
        let (mut early, mut late) = (ScriptFx::new(assets.clone()), ScriptFx::new(assets.clone()));
        early.update(&ctx(1.0, 0.016), &params);
        late.update(&ctx(6.0, 0.016), &params);
        let version = assets.scripts.problems_version();
        for _ in 0..5 {
            early.update(&ctx(1.0, 0.016), &params); // fine: reports nothing
            late.update(&ctx(6.0, 0.016), &params); // failing: reports the same thing
        }
        assert!(problem(&assets).is_some());
        assert_eq!(assets.scripts.problems_version(), version, "no flapping: the version did not move");
    }

    // ---- the scene ------------------------------------------------------------------

    #[test]
    fn a_script_layer_works_in_a_scene_and_asks_for_the_sound_only_if_it_uses_it() {
        let assets = Assets::default();
        assets.scripts.insert("quiet", "fn pixel(x, y, f) { rgb(10, 20, 30) }").unwrap();
        assets.scripts.insert("loud", "fn pixel(x, y, f) { rgb(f.bass * 255.0, 0, 0) }").unwrap();
        let mut scene = Scene::with_assets(assets.clone());
        scene.upsert_device(SceneDevice {
            id: "d".into(),
            leds: vec![crate::LedPoint { x: 0.0, y: 0.0 }],
            placement: crate::Placement { x: 10.0, y: 10.0, scale: 1.0 },
            enabled: true,
            brightness: 1.0,
        });
        let id = scene.layers()[0].id();
        scene.set_layer_effect(id, "script").unwrap();
        scene.set_layer_param(id, "script", &ParamValue::Text("quiet".into())).unwrap();
        assert!(!scene.uses_audio());
        scene.update(0.0, 0.016);
        let mut got = Vec::new();
        scene.sample_all(|_, c| got = c.to_vec());
        assert_eq!(got, vec![Rgb::new(10, 20, 30)]);

        scene.set_layer_param(id, "script", &ParamValue::Text("loud".into())).unwrap();
        assert!(scene.uses_audio(), "this one reads the bass");
        assets.audio.set(Levels { bass: 1.0, ..Levels::default() });
        scene.update(0.0, 0.016);
        scene.sample_all(|_, c| got = c.to_vec());
        assert_eq!(got, vec![Rgb::new(255, 0, 0)]);
    }

    #[test]
    fn the_scene_notices_when_what_is_wrong_with_a_script_changes() {
        let assets = Assets::default();
        assets.scripts.insert("test", "fn draw(g, f) { g.clear(rgb(1, 1, 1)); }").unwrap();
        let mut scene = Scene::with_assets(assets.clone());
        let id = scene.layers()[0].id();
        scene.set_layer_effect(id, "script").unwrap();
        scene.set_layer_param(id, "script", &ParamValue::Text("test".into())).unwrap();
        scene.update(0.0, 0.016);
        assert!(!scene.update(0.0, 0.016), "quiet");
        assets.scripts.insert("test", "fn draw(g, f) { broken(); }").unwrap();
        assert!(scene.update(0.0, 0.016), "a new problem is news");
        assert!(!scene.update(0.0, 0.016), "the same problem is not");
    }

    // ---- the examples ---------------------------------------------------------------

    #[test]
    fn every_example_compiles_runs_without_trouble_and_draws_something() {
        for example in EXAMPLES {
            let info = check(example.source).unwrap_or_else(|e| panic!("{}: {e}", example.name));
            assert!(info.param_problems.is_empty(), "{}: {:?}", example.name, info.param_problems);

            let assets = Assets::default();
            assets.scripts.insert("example", example.source).unwrap();
            let mut params = ParamSet::new(vec![ParamSpec::script("script", "Script")]);
            params.set("script", &ParamValue::Text("example".into())).unwrap();
            let mut fx = ScriptFx::new(assets.clone());
            fx.update(&ctx(0.0, 0.016), &params);
            adopt(&fx, &mut params);
            assert_eq!(fx.wants_audio(), info.sound, "{}", example.name);

            let mut lit = false;
            for frame in 0..180u32 {
                let t = frame as f32 / 60.0;
                // Loud, wandering sound with a beat now and then, in case the example uses it.
                let mut bands = [0.0f32; BANDS];
                for (i, b) in bands.iter_mut().enumerate() {
                    *b = 0.5 + 0.5 * ((t * 3.0 + i as f32).sin());
                }
                let beat = if frame % 30 == 5 { 1.0 } else { 0.0 };
                assets.audio.set(Levels { level: 0.8, bass: 0.7, mid: 0.5, treble: 0.4, beat, bands });
                fx.update(&ctx(t, 1.0 / 60.0), &params);
                assert_eq!(assets.scripts.problem("example"), None, "{} frame {frame}", example.name);
                lit |= (0..320u32).step_by(7).any(|x| (0..200u32).step_by(9).any(|y| fx.color_at(x, y) != Rgb::BLACK));
            }
            assert!(lit, "{} drew nothing in 3 seconds", example.name);
        }
    }

    #[test]
    fn the_sound_examples_follow_the_sound_and_go_quiet_in_silence() {
        for name in ["Sound bars", "Beat rings"] {
            let example = EXAMPLES.iter().find(|e| e.name == name).unwrap();
            let assets = Assets::default();
            assets.scripts.insert("example", example.source).unwrap();
            let mut params = ParamSet::new(vec![ParamSpec::script("script", "Script")]);
            params.set("script", &ParamValue::Text("example".into())).unwrap();
            let mut fx = ScriptFx::new(assets.clone());
            fx.update(&ctx(0.0, 0.016), &params);
            adopt(&fx, &mut params);
            for frame in 0..90u32 {
                fx.update(&ctx(frame as f32 / 60.0, 1.0 / 60.0), &params); // no sound at all
            }
            let lit_in_silence = (0..320u32)
                .step_by(5)
                .flat_map(|x| (0..200u32).step_by(5).map(move |y| (x, y)))
                .filter(|(x, y)| fx.color_at(*x, *y) != Rgb::BLACK)
                .count();
            assert_eq!(lit_in_silence, 0, "{name} is dark when nothing plays");
        }
    }
}
