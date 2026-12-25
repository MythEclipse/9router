use laravel::db::seeder;
use laravel::model::create;

use crate::models::User;

#[seeder(default, without_events)]
pub async fn database() -> laravel::Result<()> {
    let email = "admin@9router.local";
    let exists = User::query().filter(User::email.eq(email)).exists().await?;
    if !exists {
        let password = std::env::var("INITIAL_PASSWORD").unwrap_or_else(|_| "123456".to_string());
        create!(User {
            name: "Admin".to_string(),
            email: email.to_string(),
            email_verified_at: Some(laravel::now()),
            password: password.as_str(),
        })
        .await?;
    }

    Ok(())
}
