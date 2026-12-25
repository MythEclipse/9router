use halogen::form::{Form, FormData, Operation, TextInput};
use halogen::table::{Table, TextColumn};
use halogen::Icon;
use laravel::time::Timestamp;

use crate::admin::Section;
use crate::models::User;
use crate::policies::UserPolicy;

#[halogen::resource(
    model = User,
    policy = UserPolicy,
    slug = "users",
    model_label = "user",
    navigation_label = "Users",
    navigation_group = Section::System,
    navigation_icon = Icon::Users,
    navigation_sort = 7,
    record_title_attribute = User::name
)]
impl halogen::ResourceHooks for UserResource {
    async fn mutate_before_create(data: &mut FormData<User>, _input: &(), _user: &User) -> laravel::Result<()> {
        if data.get(User::email_verified_at).is_none() {
            data.insert(User::email_verified_at, Some(Timestamp::from(laravel::now())));
        }
        Ok(())
    }

    fn form(form: Form<User>) -> Form<User> {
        form.components((
            TextInput::new(User::name).required().max_length(255),
            TextInput::new(User::email).email().required().unique().max_length(255),
            TextInput::new(User::password)
                .password()
                .required_on(Operation::Create)
                .max_length(255),
        ))
    }

    fn table(table: Table<User>) -> Table<User> {
        table.columns((
            TextColumn::new(User::name).searchable(),
            TextColumn::new(User::email).sortable().searchable(),
            TextColumn::new(User::email_verified_at)
                .label("Verified")
                .date_time(),
            TextColumn::new(User::created_at).date_time(),
        ))
    }
}
