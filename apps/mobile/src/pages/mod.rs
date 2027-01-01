//! 每个页面一个文件。

mod composer;
mod create;
mod folders;
mod guide;
mod manage;
mod mic;
mod pairing;
mod picture;
mod session;
mod sessions;
mod settings;
mod terminal;

pub(crate) use create::create;
pub(crate) use folders::folders;
pub(crate) use guide::{first_guide, guide_page};
pub(crate) use manage::manage;
pub(crate) use pairing::{change_mac, pairing};
pub(crate) use session::session;
pub(crate) use sessions::sessions;
pub(crate) use settings::settings;
