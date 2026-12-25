use halogen::form::{Form, TextInput};
use halogen::{ActionResult, Input};
use serde::{Deserialize, Serialize};

use crate::models::User;
use crate::policies::AdminPolicy;

#[derive(Input, Serialize, Deserialize)]
pub struct ProfileForm {
    pub name: String,
    pub email: String,
}

#[halogen::page(slug = "profile", title = "Profile", policy = AdminPolicy::view_panel)]
impl halogen::Page for ProfilePage {
    fn components(form: Form<ProfileForm>) -> Form<ProfileForm> {
        form.components((
            TextInput::new(ProfileForm::name).required().max_length(255),
            TextInput::new(ProfileForm::email).email().required().max_length(255),
        ))
    }

    async fn mount(user: &User) -> laravel::Result<Option<ProfileForm>> {
        Ok(Some(ProfileForm {
            name: user.name.clone(),
            email: user.email.clone(),
        }))
    }

    async fn submit(user: &User, profile: ProfileForm) -> laravel::Result<ActionResult> {
        user.clone()
            .update()
            .name(profile.name)
            .email(profile.email)
            .await?;
        Ok(ActionResult::success("Profile saved."))
    }
}
