use crate::{
	action::Action,
	components::menu_entry,
	daw,
	icons::rotate_ccw,
	stylefns::{
		container_with_radius, menu_style, scrollable_style, text_input_with_radius,
		weaker_bordered_box,
	},
	widget::LINE_HEIGHT,
};
use fragile::Fragile;
use generic_daw_core::{
	AudioThreadMessage, Event, Transport,
	clap_host::{
		ClapId, MainThreadMessage, ParamInfoFlags, Plugin, Preset, RenderMode, Size,
		StateContextType, TimerId, events::EventFlags,
	},
};
use generic_daw_widget::{context_menu::ContextMenu, knob::Knob};
use iced::{
	Center, Element, Fill, Font, Subscription, Task,
	time::every,
	widget::{column, combo_box, container, row, rule, scrollable, space, text, text_input},
	window,
};
use log::info;
use smol::{Timer, unblock};
use std::{
	collections::{HashMap, HashSet},
	iter::repeat,
	ops::Deref as _,
	sync::mpsc::Receiver,
	time::Duration,
};
use utils::{NoClone, NoDebug, natural_cmp, unique_id};

unique_id!(PluginId);

pub use generic_daw_core::clap_host::AudioThread;

#[derive(Clone, Debug)]
pub enum Message {
	MainThread(PluginId, MainThreadMessage),
	AudioThread(PluginId, NoClone<Box<AudioThreadMessage>>),
	PluginParamValueChange(PluginId, ClapId, f32),
	HostParamValueChange(PluginId, ClapId, f32),
	TickTimer(Duration),
	LoadPreset(PluginId, Preset),
	DestroyInactive(PluginId),
	Activate(PluginId),
	SetState(PluginId, NoDebug<Box<[u8]>>),
	GuiOpen(PluginId),
	GuiOpened(PluginId, NoClone<NoDebug<Box<Fragile<Plugin>>>>),
	WindowResized(window::Id, iced::Size),
	WindowRescaled(window::Id, f32),
	WindowCloseRequested(window::Id),
	WindowClosed(window::Id),
}

#[derive(Debug)]
pub struct ClapHost {
	plugins: HashMap<PluginId, Plugin>,
	timers_of_duration: HashMap<Duration, HashMap<PluginId, HashSet<TimerId>>>,
	presets_of_plugin: HashMap<PluginId, combo_box::State<Preset>>,
	preset_of_plugin: HashMap<PluginId, Preset>,
	window_of_plugin: HashMap<PluginId, window::Id>,
	plugin_of_window: HashMap<window::Id, PluginId>,
	scale_factor_of_window: HashMap<window::Id, f32>,
	main_window_id: window::Id,
}

impl ClapHost {
	pub fn new(main_window_id: window::Id) -> Self {
		Self {
			plugins: HashMap::new(),
			presets_of_plugin: HashMap::new(),
			preset_of_plugin: HashMap::new(),
			timers_of_duration: HashMap::new(),
			window_of_plugin: HashMap::new(),
			plugin_of_window: HashMap::new(),
			scale_factor_of_window: HashMap::new(),
			main_window_id,
		}
	}

	pub fn update(
		&mut self,
		message: Message,
		transport: &Transport,
	) -> Action<daw::Instruction, Message> {
		macro_rules! plugin {
			($id:expr) => {
				plugin!($id, message)
			};
			($id:expr,$expr:expr) => {{
				let Some(plugin) = self.plugins.get_mut(&$id) else {
					let message = $expr;
					info!("retrying {message:?}");
					return Task::perform(Timer::after(Duration::from_millis(100)), |_| message)
						.into();
				};
				plugin
			}};
		}

		match message {
			Message::MainThread(id, msg) => {
				return self.handle_main_thread_message(id, msg, transport);
			}
			Message::AudioThread(id, NoClone(msg)) => {
				return self.handle_audio_thread_message(id, *msg, transport);
			}
			Message::PluginParamValueChange(id, param_id, value) => {
				plugin!(id).param_adjust_value(param_id, value);
			}
			Message::HostParamValueChange(id, param_id, value) => {
				let plugin = plugin!(id);
				if plugin.param_can_adjust_value(param_id) {
					plugin.param_adjust_value(param_id, value);
					return if plugin.is_active() {
						Action::instruction(daw::Instruction::PluginParamChanged(
							id, param_id, value,
						))
					} else {
						let mut messages = Vec::new();
						plugin.flush_event(
							Event::ParamValue {
								time: 0,
								param_id,
								value,
								flags: EventFlags::IS_LIVE,
							},
							|event| {
								if let Event::ParamValue {
									param_id, value, ..
								} = event
								{
									messages
										.push(Message::PluginParamValueChange(id, param_id, value));
								}
							},
						);
						Action::batch(
							messages
								.into_iter()
								.map(|message| self.update(message, transport)),
						)
					};
				}
			}
			Message::TickTimer(duration) => {
				self.timers_of_duration
					.get(&duration)
					.into_iter()
					.flatten()
					.flat_map(|(id, timer_ids)| repeat(id).zip(timer_ids))
					.for_each(|(id, &timer_id)| {
						if let Some(plugin) = self.plugins.get_mut(id) {
							plugin.tick_timer(timer_id);
						}
					});
			}
			Message::LoadPreset(id, preset) => {
				plugin!(id, Message::LoadPreset(id, preset)).load_preset(&preset);
			}
			Message::DestroyInactive(id) => {
				plugin!(id).destroy();

				let plugin = self.plugins.remove(&id).unwrap();
				debug_assert!(!plugin.is_active());

				self.timers_of_duration
					.retain(|_, set| set.remove(&id).is_none() || !set.is_empty());

				self.presets_of_plugin.remove(&id);
				self.preset_of_plugin.remove(&id);

				if let Some(&window) = self.window_of_plugin.get(&id) {
					return window::close(window).into();
				}
			}
			Message::Activate(id) => {
				if let Some(processor) =
					plugin!(id).activate(transport.sample_rate, transport.frames)
				{
					return Action::instruction(daw::Instruction::PluginActivate(id, processor));
				}
			}
			Message::SetState(id, state) => {
				plugin!(id, Message::SetState(id, state))
					.set_state(&state, StateContextType::ForProject);
			}
			Message::GuiOpen(id) => {
				let plugin = plugin!(id);

				return if plugin.is_shown() {
					Task::none()
				} else if !plugin.has_gui() {
					let (window, spawn) = window::open(window::Settings {
						size: (400.0, 600.0).into(),
						exit_on_close_request: false,
						level: window::Level::AlwaysOnTop,
						..window::Settings::default()
					});
					self.window_of_plugin.insert(id, window);
					self.plugin_of_window.insert(window, id);

					plugin.show();

					spawn.discard()
				} else if plugin.is_floating() {
					let mut plugin = Fragile::new(self.plugins.remove(&id).unwrap());
					window::run(self.main_window_id, move |window| {
						// SAFETY:
						// The plugin gui is destroyed before the window is closed (see
						// [`Message::WindowCloseRequested`]).
						unsafe { plugin.get_mut().set_transient(window) }
						Message::GuiOpened(id, NoClone(NoDebug(Box::new(plugin))))
					})
				} else {
					let (window, spawn) = window::open(window::Settings {
						resizable: plugin.can_resize(),
						exit_on_close_request: false,
						level: window::Level::AlwaysOnTop,
						blank: true,
						..window::Settings::default()
					});
					self.window_of_plugin.insert(id, window);
					self.plugin_of_window.insert(window, id);

					let mut plugin = Fragile::new(self.plugins.remove(&id).unwrap());
					let embed = window::run(window, move |window| {
						// SAFETY:
						// The plugin gui is destroyed before the window is closed (see
						// [`Message::WindowCloseRequested`]).
						unsafe { plugin.get_mut().set_parent(window) }
						Message::GuiOpened(id, NoClone(NoDebug(Box::new(plugin))))
					});

					spawn.discard().chain(embed)
				}
				.into();
			}
			Message::GuiOpened(id, NoClone(NoDebug(plugin))) => {
				let mut plugin = plugin.into_inner();
				plugin.show();
				self.plugins.insert(id, plugin);

				if let Some(&window) = self.window_of_plugin.get(&id)
					&& let Some(&scale_factor) = self.scale_factor_of_window.get(&window)
				{
					return self.update(Message::WindowRescaled(window, scale_factor), transport);
				}
			}
			Message::WindowResized(window, size) => {
				if let Some(&id) = self.plugin_of_window.get(&window)
					&& let plugin = plugin!(id)
					&& plugin.has_gui()
					&& let Some(&scale_factor) = self.scale_factor_of_window.get(&window)
					&& let size = size * scale_factor
					&& let size = Size::from_physical((size.width, size.height))
					&& let Some(new_size) = plugin.resize(size)
					&& let Some(plugin_scale) = plugin.get_scale()
					&& !size.approx_eq(new_size, plugin_scale)
				{
					return window::resize(window, new_size.to_logical(plugin_scale).into()).into();
				}
			}
			Message::WindowRescaled(window, scale_factor) => {
				self.scale_factor_of_window.insert(window, scale_factor);

				if let Some(&id) = self.plugin_of_window.get(&window)
					&& let plugin = plugin!(id)
					&& plugin.has_gui()
				{
					let plugin_scale = plugin.set_scale(scale_factor);
					if let Some(size) = plugin.get_size() {
						return window::resize(window, size.to_logical(plugin_scale).into()).into();
					}
				}
			}
			Message::WindowCloseRequested(window) => {
				if let Some(&id) = self.plugin_of_window.get(&window) {
					return self.handle_main_thread_message(
						id,
						MainThreadMessage::GuiClosed,
						transport,
					);
				}
			}
			Message::WindowClosed(window) => {
				let id = self.plugin_of_window.remove(&window).unwrap();
				self.window_of_plugin.remove(&id).unwrap();
				self.scale_factor_of_window.remove(&window);
			}
		}

		Action::none()
	}

	fn handle_main_thread_message(
		&mut self,
		id: PluginId,
		message: MainThreadMessage,
		transport: &Transport,
	) -> Action<daw::Instruction, Message> {
		macro_rules! plugin {
			() => {
				plugin!(message)
			};
			($expr:expr) => {{
				let Some(plugin) = self.plugins.get_mut(&id) else {
					let message = Message::MainThread(id, $expr);
					info!("retrying {message:?}");
					return Task::perform(Timer::after(Duration::from_millis(100)), |_| message)
						.into();
				};
				plugin
			}};
		}

		match message {
			MainThreadMessage::RequestCallback => plugin!().call_on_main_thread_callback(),
			MainThreadMessage::RequestFlush => {
				let mut messages = Vec::new();

				plugin!().flush_inactive::<Event>(|event| {
					if let Event::ParamValue {
						param_id, value, ..
					} = event
					{
						messages.push(Message::PluginParamValueChange(id, param_id, value));
					}
				});

				return Action::batch(
					messages
						.into_iter()
						.map(|message| self.update(message, transport)),
				);
			}
			MainThreadMessage::GuiRequestResize(size) => {
				if let Some(&window) = self.window_of_plugin.get(&id)
					&& let Some(plugin_scale) = plugin!().get_scale()
				{
					return window::resize(window, size.to_logical(plugin_scale).into()).into();
				}
			}
			MainThreadMessage::GuiRequestShow => plugin!().show(),
			MainThreadMessage::GuiRequestHide => plugin!().hide(),
			MainThreadMessage::GuiClosed => {
				if let Some(&window) = self.window_of_plugin.get(&id) {
					plugin!().destroy();
					return window::close(window).into();
				}
			}
			MainThreadMessage::RegisterTimer(timer_id, duration) => {
				self.timers_of_duration
					.entry(duration)
					.or_default()
					.entry(id)
					.or_default()
					.insert(timer_id);
			}
			MainThreadMessage::UnregisterTimer(timer_id) => {
				if let Some(timers) = self
					.timers_of_duration
					.values_mut()
					.filter_map(|timers| timers.get_mut(&id))
					.find(|timers| timers.contains(&timer_id))
				{
					timers.remove(&timer_id);
				}
			}
			MainThreadMessage::RescanParams => plugin!().rescan_params(),
			MainThreadMessage::PresetDiscovered(preset) => {
				plugin!(MainThreadMessage::PresetDiscovered(preset))
					.preset_discovered(preset.clone());

				let presets = self.presets_of_plugin.entry(id).or_default();
				if let Err(i) = presets
					.options()
					.binary_search_by(|p| natural_cmp(p.name.as_bytes(), preset.name.as_bytes()))
				{
					presets.insert(i, preset);
				}
			}
			MainThreadMessage::PresetLoaded(preset) => _ = self.preset_of_plugin.insert(id, preset),
		}

		Action::none()
	}

	fn handle_audio_thread_message(
		&mut self,
		id: PluginId,
		message: AudioThreadMessage,
		transport: &Transport,
	) -> Action<daw::Instruction, Message> {
		macro_rules! plugin {
			($expr:expr) => {{
				let Some(plugin) = self.plugins.get_mut(&id) else {
					let message = Message::AudioThread(id, NoClone(Box::new($expr)));
					info!("retrying {message:?}");
					return Task::perform(Timer::after(Duration::from_millis(100)), |_| message)
						.into();
				};
				plugin
			}};
		}

		match message {
			AudioThreadMessage::Restart(processor) => {
				let plugin = plugin!(AudioThreadMessage::Restart(processor));
				plugin.deactivate::<Event>(processor.into_clap());
				return Action::instruction(daw::Instruction::PluginRestart(
					id,
					plugin.activate(transport.sample_rate, transport.frames),
				));
			}
			AudioThreadMessage::Deactivate(processor) => {
				plugin!(AudioThreadMessage::Deactivate(processor))
					.deactivate::<Event>(processor.into_clap());
			}
			AudioThreadMessage::Destroy(processor) => {
				plugin!(AudioThreadMessage::Destroy(processor))
					.deactivate::<Event>(processor.into_clap());
				return self.update(Message::DestroyInactive(id), transport);
			}
		}

		Action::none()
	}

	pub fn view(&self, window: window::Id) -> Option<Element<'_, Message>> {
		let id = *self.plugin_of_window.get(&window)?;
		let Some(plugin) = &self.plugins.get(&id) else {
			return Some(space().into());
		};

		debug_assert!(!plugin.has_gui());

		Some(
			column![
				row![
					text(&*plugin.descriptor().name)
						.size(LINE_HEIGHT)
						.line_height(1.0)
						.font(Font::MONOSPACE),
					space::horizontal(),
					self.presets_of_plugin.get(&id).map(|state| combo_box(
						state,
						"Load Preset",
						self.preset_of_plugin.get(&id),
						move |preset| Message::LoadPreset(id, preset)
					)
					.input_style(text_input_with_radius(text_input::default, 5))
					.menu_style(menu_style)),
				]
				.align_y(Center),
				rule::horizontal(1),
				scrollable(
					row(plugin.params().map(|param| {
						column![
							ContextMenu::new(
								Knob::new(param.range.clone(), param.value, move |value| {
									Message::HostParamValueChange(id, param.id, value)
								})
								.default(param.default)
								.radius(25.0)
								.enabled(plugin.is_active())
								.stepped(param.flags.contains(ParamInfoFlags::IS_STEPPED))
								.maybe_tooltip(param.value_text.as_deref()),
								move || container(
									menu_entry(rotate_ccw(), "Reset", "Ctrl-Click").on_press(
										Message::HostParamValueChange(id, param.id, param.default)
									),
								)
								.width(160)
								.style(container_with_radius(weaker_bordered_box, 5))
								.into()
							),
							if param.module.is_empty() {
								text(&*param.name)
							} else {
								text!("{}/{}", &param.module, &param.name)
							}
							.align_x(Center)
							.wrapping(text::Wrapping::WordOrGlyph)
						]
						.width(70)
						.align_x(Center)
						.spacing(5)
						.into()
					}))
					.spacing(10)
					.wrap()
					.vertical_spacing(10)
				)
				.width(Fill)
				.spacing(5)
				.style(scrollable_style)
			]
			.padding(10)
			.spacing(5)
			.into(),
		)
	}

	pub fn title(&self, window: window::Id) -> Option<String> {
		self.plugin_of_window
			.get(&window)
			.and_then(|id| self.plugins.get(id))
			.map(|plugin| plugin.descriptor().name.deref().to_owned())
	}

	pub fn scale_factor(&self, window: window::Id) -> Option<f32> {
		if let Some(&plugin) = self.plugin_of_window.get(&window)
			&& let Some(plugin) = self.plugins.get(&plugin)
			&& let Some(plugin_scale) = plugin.get_scale()
			&& let Some(&scale_factor) = self.scale_factor_of_window.get(&window)
		{
			Some(plugin_scale / scale_factor)
		} else {
			None
		}
	}

	pub fn subscription(&self) -> Subscription<Message> {
		Subscription::batch(
			self.timers_of_duration
				.iter()
				.filter(|(_, v)| v.values().any(|v| !v.is_empty()))
				.map(|(&k, _)| every(k).with(k).map(|(k, _)| Message::TickTimer(k)))
				.chain([window::events().filter_map(|(id, event)| match event {
					window::Event::Resized(size) => Some(Message::WindowResized(id, size)),
					window::Event::Opened { scale_factor, .. }
					| window::Event::Rescaled(scale_factor) => Some(Message::WindowRescaled(id, scale_factor)),
					window::Event::CloseRequested => Some(Message::WindowCloseRequested(id)),
					window::Event::Closed => Some(Message::WindowClosed(id)),
					_ => None,
				})]),
		)
	}

	pub fn plugin_add(
		&mut self,
		id: PluginId,
		plugin: Plugin,
		receiver: Receiver<MainThreadMessage>,
	) -> Task<Message> {
		self.plugins.insert(id, plugin);
		let (sender, stream) = smol::channel::unbounded();
		Task::batch([
			Task::future(unblock(move || {
				for msg in receiver {
					sender.try_send(msg).unwrap();
				}
			}))
			.discard(),
			Task::run(stream, move |msg| Message::MainThread(id, msg)),
		])
	}

	pub fn set_render_mode(&mut self, render_mode: RenderMode) {
		for plugin in self.plugins.values_mut() {
			plugin.set_render_mode(render_mode);
		}
	}

	pub fn get_state(&mut self, id: PluginId, context_type: StateContextType) -> Option<Box<[u8]>> {
		self.plugins.get_mut(&id)?.get_state(context_type)
	}
}
