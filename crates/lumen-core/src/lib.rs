//! OpenLumen core: pure, synchronous, no I/O.
//!
//! Pipeline: `effect -> canvas -> per-device LED sampling -> brightness/gamma`.

pub mod audio;
pub mod audio_fx;
pub mod blend;
pub mod canvas;
pub mod color;
pub mod effects;
pub mod image_fx;
pub mod images;
pub mod layout;
pub mod params;
pub mod scene;
pub mod script;
pub mod script_canvas;
pub mod script_fx;

pub use audio::{AudioFeed, Levels};
pub use blend::BlendMode;
pub use canvas::{Canvas, CANVAS_HEIGHT, CANVAS_WIDTH};
pub use color::Rgb;
pub use images::{Assets, Image, ImageError, ImageInfo, ImageLibrary};
pub use layout::{LedPoint, Placement};
pub use params::{ParamKind, ParamSet, ParamSpec, ParamValue};
pub use scene::{Layer, LayerPatch, LayerSpec, Scene, SceneDevice, SceneError};
