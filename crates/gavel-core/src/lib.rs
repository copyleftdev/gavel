//! The pure core of `jif`, a Unix filter that asks Jev one yes/no question per record.
//!
//! Jev only judges. Framing, limits, the keep rule, the answer cache, receipts and output order
//! live here, and nothing here touches the network: the caller supplies an [`run::Oracle`].

pub mod cache;
pub mod decide;
pub mod files;
pub mod frame;
pub mod request;
pub mod run;
pub mod secret;
