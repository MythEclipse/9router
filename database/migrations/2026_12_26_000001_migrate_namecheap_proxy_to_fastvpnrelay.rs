use laravel::db;

pub async fn migrate(_tx: &mut db::Transaction<'_>) -> laravel::Result<()> {
    crate::services::gateway::proxy::migrate_legacy_namecheap_proxies().await?;
    Ok(())
}
