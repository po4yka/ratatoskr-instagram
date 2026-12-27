//! The routes of the product listener: the read routes, the receipt of a Data Export, and the
//! internal route that states a source again.

use axum::Router;

use ratatoskr_instagram_archive::Database;
use ratatoskr_instagram_archive::data_export::DataExportStore;

/// Builds the product router without the Data Export lane.
pub fn product_router(database: Database) -> Router {
    product_router_with_data_exports(database, None)
}

/// Builds the product router. `data_exports` is present while the Data Export lane is enabled.
pub fn product_router_with_data_exports(
    database: Database,
    data_exports: Option<DataExportStore>,
) -> Router {
    crate::read_api::router(database.clone())
        .merge(crate::receipt::router(data_exports))
        .merge(crate::restatements::router(database))
}
