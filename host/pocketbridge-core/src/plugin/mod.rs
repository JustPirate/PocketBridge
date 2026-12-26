pub mod catalog;
pub mod dynamic_adapter;
pub mod manager;
pub mod manifest;

pub use catalog::{default_catalog, find_catalog_plugin, find_planned_plugin, planned_catalog};
pub use dynamic_adapter::DynamicPluginAdapter;
pub use manager::{PluginManager, PLUGIN_SYNC_CHUNK_SIZE};
pub use manifest::{CapabilityStatus, PluginKind, PluginManifest, PluginRequirements};
