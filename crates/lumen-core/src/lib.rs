//! OpenLumen core: pure, synchronous, no I/O.
//!
//! Pipeline: `effect -> canvas -> per-device LED sampling -> brightness/gamma`.

pub mod canvas;
pub mod color;
pub mod effects;
pub mod image_fx;
pub mod images;
pub mod layout;
pub mod params;
pub mod scene;

pub use canvas::{Canvas, CANVAS_HEIGHT, CANVAS_WIDTH};
pub use color::Rgb;
pub use images::{Assets, Image, ImageError, ImageInfo, ImageLibrary};
pub use layout::{LedPoint, Placement};
pub use params::{ParamKind, ParamSet, ParamSpec, ParamValue};
pub use scene::{Scene, SceneDevice, SceneError};
