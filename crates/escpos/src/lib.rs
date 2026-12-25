//! ESC/POS support for the print simulator: tokenizer, interpreter,
//! renderer, status replies and a command builder.

pub mod builder;
pub mod codepage;
pub mod command;
pub mod doc;
pub mod render;
pub mod status;

pub use builder::{sample_receipt, Builder};
pub use doc::{parse, Document};
pub use render::{render, Canvas, Rasterizer};
