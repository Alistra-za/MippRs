//! Texture rules and settings, with Tessalith's DDS mip editing and header reader.

#![forbid(unsafe_code)]

pub mod config;
pub mod facts;
pub mod files;
pub mod mods;
pub mod output;
pub mod rules;
pub mod run;
pub mod settings;
mod special_mips;
pub mod window;
pub mod work;

pub use engine::mip_edit::{
    add, levels_to_add, levels_to_drop, replace, resize, Alpha, Content, Refused,
};
pub use texcore::dds::{read_dds_header, DdsFile};
