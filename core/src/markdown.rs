//! Markdown: splitting a note into whole-line blocks and reading its headings.

pub mod blocks;
pub mod render;
pub mod shape;
pub mod table;
pub mod toc;

pub use blocks::{Block, BlockKind};
