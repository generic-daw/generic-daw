#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use daw::{CRASHES_DIR, Daw, format_now};
use iced::{Result, daemon};
use icons::LUCIDE_BYTES;
use log::LevelFilter;
use state::State;
use std::{backtrace::Backtrace, fs::File, io::Write as _, sync::Arc};

mod action;
mod arrangement;
mod arrangement_view;
mod clap_host;
mod components;
mod config;
mod config_view;
mod daw;
mod file_tree;
mod icons;
mod operation;
mod plugin_picker;
mod state;
mod stylefns;
mod theme;
mod widget;

fn main() -> Result {
	install_panic_hook();

	env_logger::builder()
		.filter_level(LevelFilter::Warn)
		.parse_default_env()
		.init();

	daemon(Daw::create, Daw::update, Daw::view)
		.title(Daw::title)
		.theme(Daw::theme)
		.scale_factor(Daw::scale_factor)
		.subscription(Daw::subscription)
		.font(LUCIDE_BYTES)
		.run()
}

fn install_panic_hook() {
	let default_hook = std::panic::take_hook();
	std::panic::set_hook(Box::new(move |info| {
		default_hook(info);
		let crash_log = Arc::from(CRASHES_DIR.join(format!("{}.log", format_now())));
		if let Ok(mut file) = File::create(&crash_log) {
			let current_thread = std::thread::current();
			let current_thread_name = current_thread.name().unwrap_or("<unnamed>");
			let backtrace = Backtrace::force_capture();
			write!(
				file,
				"thread '{current_thread_name}' {info}\nstack backtrace:\n{backtrace}",
			)
			.unwrap();
			let mut state = State::read();
			state.crash_log = Some(crash_log);
			state.write();
		}
	}));
}
