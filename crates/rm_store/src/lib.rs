//! Persistência de "Meus Lugares" em formato `GeoPackage` interno.

pub mod gpkg_binary;
pub mod store;

pub use store::{PlacesStore, StoreError, default_places_db_path};
