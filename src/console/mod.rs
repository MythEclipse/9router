mod inspire;
mod legacy;
mod make_halogen_user;
mod router;
mod update;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.command("inspire").hourly();
}
