#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod calendar;
mod form;
mod plan;
mod ui;

fn main() {
    pulse_ui::run("Agenda", ui::Agenda::new);
}
