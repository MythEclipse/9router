use laravel::console::{Console, command};
use laravel::model::create;
use laravel::time::Timestamp;

use crate::models::User;

/// Create a user account for the Halogen dashboard panel.
#[command("make:halogen-user")]
async fn make_halogen_user(
    console: &mut Console,
    name: String,
    email: String,
    password: String,
    verified: Option<String>,
) -> laravel::Result<()> {
    let verified_at: Option<Timestamp> =
        matches!(verified.as_deref(), Some("true" | "1" | "yes")).then(|| laravel::now().into());
    let user = create!(User {
        name,
        email,
        password: password.as_str(),
        email_verified_at: verified_at,
    })
    .await?;
    console.line(format!("Created Halogen user {} ({})", user.name, user.email));
    Ok(())
}
