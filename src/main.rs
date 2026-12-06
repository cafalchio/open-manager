use std::sync::Arc;

use axum::{Router, routing::get};

mod handlers;
mod health;

static APP_HOST: &str = "0.0.0.0:3000";

fn router(databases: handlers::ReportDatabases) -> Router {
    Router::new()
        .route("/", get(handlers::dashboard))
        .route("/dashboard.css", get(handlers::stylesheet))
        .route("/dashboard.js", get(handlers::script))
        .route("/api/issues/health", get(handlers::health))
        .with_state(Arc::new(databases))
}

#[tokio::main]
async fn main() {
    let databases = handlers::ReportDatabases::load()
        .await
        .expect("Could not initialize repository storage");

    let app = router(databases);
    let host = std::env::var("APP_HOST").unwrap_or_else(|_| APP_HOST.to_owned());
    let listener = tokio::net::TcpListener::bind(&host).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
