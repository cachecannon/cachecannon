//! `protocol = "dma"`: RESP carries the commands, libfabric carries the payload.

pub mod advertisement;
pub mod checksum;
mod client;
pub mod command;
mod connection;
pub mod error;
pub mod fabric;

pub use advertisement::{Advertisement, AdvertisementError, decode_hex, encode_hex};
pub use checksum::checksum;
#[doc(hidden)]
pub use client::set_receive_buffer_registration_limit;
pub(crate) use client::{DmaClient, Error as DmaClientError};
pub use command::{
    Dialect, DmaCommand, DmaGetOptions, DmaSetOptions, TransferReceipt, TransferReply,
};
pub(crate) use connection::{dma_connection_task, open_fabric, source_window};
pub use error::DmaError;
pub use fabric::{
    DmaBuffer, DmaFabric, FabricConfig, ProgressGuard, Provider, RegionWindow, discover_domains,
};
