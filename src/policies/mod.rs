use laravel::auth::policy;

use crate::models::User;

fn is_verified_panel_user(user: &User) -> bool {
    user.email_verified_at.is_some()
}

pub struct AdminPolicy;

#[policy]
impl AdminPolicy {
    pub fn view_panel(user: &User) -> bool {
        is_verified_panel_user(user)
    }
}

pub struct UserPolicy;

#[policy]
impl UserPolicy {
    pub fn view_any(user: &User) -> bool {
        is_verified_panel_user(user)
    }
    pub fn view(user: &User, _target: &User) -> bool {
        is_verified_panel_user(user)
    }
    pub fn create(user: &User) -> bool {
        is_verified_panel_user(user)
    }
    pub fn update(user: &User, _target: &User) -> bool {
        is_verified_panel_user(user)
    }
    pub fn delete(user: &User, target: &User) -> bool {
        is_verified_panel_user(user) && user.id != target.id
    }
}
