use crate::{
	action::Action,
	arrangement::{
		Arrangement,
		midi_pattern::MidiPattern,
		node::{Node, NodeType},
		sample::Sample,
		track,
	},
	clap_host::{self, ClapHost, PluginId},
	components::{icon_button, menu_entry, text_icon_button},
	config::Config,
	daw::{self, Tab},
	file_tree::FileKind,
	icons::{
		arrow_up_down, chevron_down, chevron_up, chevrons_left_right_ellipsis, circle_ellipsis,
		copy, grip_horizontal, grip_vertical, midi_port, plus, power, power_off, rotate_ccw,
		snowflake, volume_2, x,
	},
	operation::scroll_into_view,
	state::{DEFAULT_SPLIT_WIDTH, MIN_SPLIT_WIDTH, State},
	stylefns::{
		button_with_radius, container_with_radius, selectable_box, slider_with_radius, split_style,
		sweeten_column_style, sweeten_column_with_radius, sweeten_row_style,
		sweeten_row_with_radius, text_input_transparent, weak_bordered_box, weaker_bordered_box,
		weakest_bordered_box,
	},
	widget::{
		Delta, LINE_HEIGHT, TEXT_HEIGHT,
		clip::{AudioClipRef, Clip, MidiClipRef},
		frames_per_px,
		note::Note,
		piano::Piano,
		piano_roll::{self, PianoRoll},
		playlist::{self, Playlist},
		seeker::Seeker,
		track::Track,
	},
};
use generic_daw_core::{
	AudioThread, Batch, Channels, MidiClip, MidiKey, MidiNote, MidiNoteId, MidiPatternId, NodeId,
	PanMode, Point, PullSlot, SampleId, ThreadPool,
	clap_host::PluginDescriptor,
	time::{BeatRange, BeatTime, SecondsTime},
};
use generic_daw_project::proto;
use generic_daw_widget::{
	context_menu::ContextMenu,
	knob::Knob,
	peak_meter::{MAX_VOL, PeakMeter},
	select_area::{self, SelectArea},
};
use iced::{
	Center, Element, Fill, Shrink, Subscription, Task, Vector, border, keyboard,
	mouse::Interaction,
	padding,
	time::every,
	widget::{
		button, center, center_x, center_y, column, container, mouse_area, opaque,
		operation::snap_to_end, row, rule, scrollable, slider, space, text, text_input,
		vertical_slider,
	},
	window::frames,
};
use iced_split::{Split, Strategy};
use smol::unblock;
use std::{
	cell::RefCell,
	cmp::{Ordering, Reverse},
	collections::HashMap,
	iter::repeat,
	path::Path,
	sync::Arc,
	time::Duration,
};
use sweeten::widget::drag::DragEvent;
use utils::{NoClone, NoDebug};

#[derive(Clone, Debug)]
pub enum Message {
	RebuildStream(NoClone<NoDebug<Box<(AudioThread, ThreadPool)>>>),
	Batch(NoClone<Box<Batch>>),
	DrainQueue,
	RequestUpdate,

	Connect(NodeId, NodeId),
	SetMix(NodeId, NodeId, f32),
	Disconnect(NodeId, NodeId),
	ToggleKind(NodeId),

	AudioPreview(SampleId),

	ChannelAdd,
	ChannelInsert(NodeId),
	ChannelRemove(NodeId),
	ChannelMove(DragEvent),
	ChannelSelect(NodeId),
	ChannelDuplicate(NodeId),
	ChannelNameChanged(NodeId, Arc<str>),
	ChannelVolumeChanged(NodeId, f32),
	ChannelPanChanged(NodeId, PanMode),
	ChannelToggleEnabled(NodeId),
	ChannelToggleBypassed(NodeId),

	PluginPicker,
	PluginAdd(Box<PluginDescriptor>),
	PluginAddTo(NodeId, Box<PluginDescriptor>, bool),
	PluginRemove(NodeId, usize),
	PluginMove(NodeId, DragEvent),
	PluginDuplicate(NodeId, usize),
	PluginSetState(NodeId, usize, NoDebug<Box<[u8]>>),
	PluginShow(PluginId),
	PluginMixChanged(NodeId, usize, f32),
	PluginToggleActive(NodeId, usize),

	SampleLoaded(Option<Box<Sample>>),
	MidiPatternLoaded(Option<Box<MidiPattern>>),
	AudioClipAdd(SampleId, Option<usize>, BeatTime),
	MidiClipAdd(MidiPatternId, Option<usize>, BeatTime),

	TrackAdd,
	TrackInsert(NodeId),
	TrackRemove(NodeId),
	TrackMove(DragEvent),
	TrackDuplicate(NodeId),
	TrackToggleEnabled(NodeId),
	TrackToggleSolo(NodeId),

	SeekTo(SecondsTime),
	SetLoopMarker(Option<BeatRange>),

	InputChangeChannels(NodeId, Channels),
	InputToggleAudioRecording(NodeId),
	InputToggleMidiRecording(NodeId),

	OutputChangeChannels(NodeId, Channels),

	Freeze(NodeId),
	FreezeDone(NodeId, Box<Sample>, BeatTime),

	PlaylistAction(playlist::Action),
	PianoRollAction(piano_roll::Action),

	ArrowUp(Tab),
	ArrowDown(Tab),
	ArrowLeft(Tab),
	ArrowRight(Tab),
	TransposeOctUp(Tab),
	TransposeOctDown(Tab),
	Quantize(Tab),
	Join(Tab),
	SelectAll(Tab),
	SelectInverse(Tab),
	Escape(Tab),
	ToggleEnabled(Tab),
	ToggleSolo(Tab),
	Duplicate(Tab),
	Delete(Tab),
	Invert(Tab),
	Reverse(Tab),
	Normalize(Tab),

	OnDrag(f32),
	OnDragEnd,
	OnDoubleClick,
}

#[derive(Debug)]
pub struct ArrangementView {
	pub arrangement: Arrangement,

	playlist: RefCell<playlist::State>,
	piano_roll: RefCell<piano_roll::State>,
	midi_clip: Option<(usize, usize)>,

	selected: NodeId,
	loading: usize,
}

impl ArrangementView {
	pub fn new(
		mut arrangement: Arrangement,
		state: &State,
		view: Option<proto::ViewState>,
	) -> Self {
		let view = view.unwrap_or(proto::ViewState {
			playlist: proto::TabState {
				position: proto::Vector { x: 0.0, y: 0.0 },
				scale: proto::Vector { x: -5.0, y: 85.0 },
			},
			piano_roll: proto::TabState {
				position: proto::Vector {
					x: 0.0,
					y: 43.0 * LINE_HEIGHT,
				},
				scale: proto::Vector {
					x: -7.0,
					y: LINE_HEIGHT,
				},
			},
		});

		if state.metronome {
			arrangement.toggle_metronome();
		}

		let selected = arrangement.master().id;

		Self {
			arrangement,

			playlist: RefCell::new(playlist::State::new(
				Vector::new(view.playlist.position.x, view.playlist.position.y),
				Vector::new(view.playlist.scale.x, view.playlist.scale.y),
			)),
			piano_roll: RefCell::new(piano_roll::State::new(
				Vector::new(view.piano_roll.position.x, view.piano_roll.position.y),
				Vector::new(view.piano_roll.scale.x, view.piano_roll.scale.y),
			)),
			midi_clip: None,

			selected,
			loading: 0,
		}
	}

	pub fn update(
		&mut self,
		message: Message,
		config: &Config,
		state: &mut State,
	) -> Action<daw::Instruction, Message> {
		match message {
			Message::RebuildStream(NoClone(NoDebug(processor))) => {
				return self
					.arrangement
					.rebuild_stream(*processor, config)
					.map(Box::new)
					.map(NoDebug)
					.map(NoClone)
					.map(Message::RebuildStream)
					.into();
			}
			Message::Batch(NoClone(msg)) => {
				let before = self.arrangement.transport().position;
				self.arrangement.update(*msg);
				let after = self.arrangement.transport().position;
				self.autoscroll(before, after, config, state);
			}
			Message::DrainQueue => _ = self.arrangement.drain_queue(),
			Message::RequestUpdate => self.arrangement.request_update(),
			Message::Connect(from, to) => self.arrangement.connect(from, to),
			Message::SetMix(from, to, mix) => self.arrangement.set_mix(from, to, mix),
			Message::Disconnect(from, to) => self.arrangement.disconnect(from, to),
			Message::ToggleKind(node) => {
				if let Some(track) = self.arrangement.toggle_kind(node) {
					self.update_selection(|c| update_selection_delete_track(c, track));
				}
			}
			Message::AudioPreview(sample) => self.arrangement.set_audio_preview(Some(sample)),
			Message::ChannelAdd => {
				self.selected = self.arrangement.add_channel();
				return Action::batch([
					self.update(
						Message::Connect(self.selected, self.arrangement.master().id),
						config,
						state,
					),
					snap_to_end("mixer").into(),
				]);
			}
			Message::ChannelInsert(node) => {
				let node = self
					.arrangement
					.insert_channel(self.arrangement.channel_of(node).unwrap() + 1);
				return Action::batch([
					self.update(
						Message::Connect(node, self.arrangement.master().id),
						config,
						state,
					),
					self.update(Message::ChannelSelect(node), config, state),
				]);
			}
			Message::ChannelRemove(node) => {
				if self.selected == node {
					self.select_next();
					if self.selected == node {
						self.select_prev();
					}
				}

				self.arrangement.remove_channel(node);
			}
			Message::ChannelMove(event) => {
				if let DragEvent::Dropped {
					index,
					target_index,
				} = event
					&& index != target_index
				{
					self.arrangement.move_channel(index, target_index);
				}
			}
			Message::ChannelSelect(node) => {
				self.selected = node;
				return scroll_into_view(
					"mixer",
					self.arrangement.node(self.selected).widget_id.clone(),
				)
				.into();
			}
			Message::ChannelDuplicate(node) => {
				let (node, instructions) = self.arrangement.duplicate_channel(node);
				return Action::batch(
					instructions
						.into_iter()
						.map(Action::instruction)
						.chain([self.update(Message::ChannelSelect(node), config, state)]),
				);
			}
			Message::ChannelNameChanged(node, name) => {
				self.arrangement.channel_name_changed(node, name);
			}
			Message::ChannelVolumeChanged(node, mut volume) => {
				let db = amp_to_db(volume.abs());
				let nearest = (db / 6.0).round() * 6.0;
				if (db - nearest).abs() < 0.15 {
					volume = db_to_amp(nearest).copysign(volume);
				} else {
					let nearest = (db / 3.0).round() * 3.0;
					if (db - nearest).abs() < 0.05 {
						volume = db_to_amp(nearest).copysign(volume);
					}
				}

				self.arrangement.channel_volume_changed(node, volume);
			}
			Message::ChannelPanChanged(node, mut pan) => {
				let snap = |pan: &mut f32| {
					if pan.abs() < 0.015 {
						*pan = 0.0;
					}
				};

				match &mut pan {
					PanMode::Stereo(pan) => snap(pan),
					PanMode::SplitStereo(l, r) => {
						snap(l);
						snap(r);
					}
				}

				self.arrangement.channel_pan_changed(node, pan);
			}
			Message::ChannelToggleEnabled(node) => self.arrangement.channel_toggle_enabled(node),
			Message::ChannelToggleBypassed(node) => self.arrangement.channel_toggle_bypassed(node),
			Message::PluginPicker => {
				return Action::instruction(daw::Instruction::Message(
					daw::Message::TogglePluginPicker,
				));
			}
			Message::PluginAdd(descriptor) => {
				return self.update(
					Message::PluginAddTo(self.selected, descriptor, true),
					config,
					state,
				);
			}
			Message::PluginAddTo(node, descriptor, show) => {
				if let Some((plugin, instruction)) = self.arrangement.plugin_add(node, *descriptor)
				{
					let mut action = Action::instruction(instruction);
					if show {
						action = Action::batch([
							action,
							Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
								clap_host::Message::Activate(plugin),
							))),
							Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
								clap_host::Message::GuiOpen(plugin),
							))),
						]);
					}
					return action;
				}
			}
			Message::PluginRemove(node, i) => {
				let plugin = self.arrangement.plugin_remove(node, i);
				if !plugin.active {
					return Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
						clap_host::Message::DestroyInactive(plugin.id),
					)));
				}
			}
			Message::PluginMove(node, event) => {
				if let DragEvent::Dropped {
					index,
					target_index,
				} = event
					&& index != target_index
				{
					self.arrangement.plugin_move(node, index, target_index);
				}
			}
			Message::PluginDuplicate(node, i) => {
				if let Some(instructions) = self.arrangement.plugin_duplicate(node, i) {
					return Action::batch(instructions.into_iter().map(Action::instruction));
				}
			}
			Message::PluginSetState(node, i, state) => {
				let plugin = self.arrangement.node(node).plugins[i].id;
				return Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
					clap_host::Message::SetState(plugin, state),
				)));
			}
			Message::PluginShow(plugin) => {
				return Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
					clap_host::Message::GuiOpen(plugin),
				)));
			}
			Message::PluginMixChanged(node, i, mut mix) => {
				if (mix.abs() - 0.5).abs() < 0.005 {
					mix = 0.5f32.copysign(mix);
				}

				self.arrangement.plugin_mix_changed(node, i, mix);
			}
			Message::PluginToggleActive(node, i) => {
				let plugin = &self.arrangement.node(node).plugins[i];
				if plugin.active {
					self.arrangement.plugin_deactivate(node, i);
				} else {
					return Action::instruction(daw::Instruction::Message(daw::Message::ClapHost(
						clap_host::Message::Activate(plugin.id),
					)));
				}
			}
			Message::SampleLoaded(loaded) => {
				self.loading -= 1;
				if let Some(sample) = loaded {
					self.arrangement.add_sample(*sample);
				}
			}
			Message::MidiPatternLoaded(loaded) => {
				self.loading -= 1;
				if let Some(pattern) = loaded {
					self.arrangement.add_midi_pattern(*pattern);
				}
			}
			Message::AudioClipAdd(id, track, pos) => {
				let (track, task) = if let Some(track) = track
					&& track < self.arrangement.tracks().len()
				{
					(track, Action::none())
				} else {
					let track = self.arrangement.tracks().len();
					(track, self.update(Message::TrackAdd, config, state))
				};
				let clip = self.arrangement.add_audio_clip_from_sample(track, pos, id);
				self.playlist.get_mut().primary.insert((track, clip));
				return task;
			}
			Message::MidiClipAdd(id, track, pos) => {
				let (track, task) = if let Some(track) = track
					&& track < self.arrangement.tracks().len()
				{
					(track, Action::none())
				} else {
					let track = self.arrangement.tracks().len();
					(track, self.update(Message::TrackAdd, config, state))
				};
				let clip = self.arrangement.add_midi_clip_from_pattern(track, pos, id);
				self.playlist.get_mut().primary.insert((track, clip));
				return task;
			}
			Message::TrackAdd => {
				self.selected = self.arrangement.add_track();
				return Action::batch([
					self.update(
						Message::Connect(self.selected, self.arrangement.master().id),
						config,
						state,
					),
					scroll_into_view(
						"mixer",
						self.arrangement.node(self.selected).widget_id.clone(),
					)
					.into(),
				]);
			}
			Message::TrackInsert(node) => {
				let node = self
					.arrangement
					.insert_track(self.arrangement.track_of(node).unwrap() + 1);
				return Action::batch([
					self.update(
						Message::Connect(node, self.arrangement.master().id),
						config,
						state,
					),
					self.update(Message::ChannelSelect(node), config, state),
				]);
			}
			Message::TrackRemove(node) => {
				if self.selected == node {
					self.select_next();
					if self.selected == node {
						self.select_prev();
					}
				}

				let track = self.arrangement.remove_track(node);
				self.update_selection(|c| update_selection_delete_track(c, track));
			}
			Message::TrackMove(event) => {
				if let DragEvent::Dropped {
					index,
					target_index,
				} = event
					&& index != target_index
				{
					self.arrangement.move_track(index, target_index);
					self.update_selection(|c| update_selection_move_track(c, index, target_index));
				}
			}
			Message::TrackDuplicate(node) => {
				let (node, instructions) = self.arrangement.duplicate_track(node);
				return Action::batch(
					instructions
						.into_iter()
						.map(Action::instruction)
						.chain([self.update(Message::ChannelSelect(node), config, state)]),
				);
			}
			Message::TrackToggleEnabled(node) => self.arrangement.track_toggle_enabled(node),
			Message::TrackToggleSolo(node) => self.arrangement.track_toggle_solo(node),
			Message::SeekTo(pos) => self.arrangement.seek_to(pos),
			Message::SetLoopMarker(marker) => self.arrangement.set_loop_range(marker),
			Message::InputChangeChannels(node, channels) => {
				self.arrangement.input_change_channels(node, channels);
			}
			Message::InputToggleAudioRecording(node) => {
				self.arrangement.input_toggle_audio_recording(node);
			}
			Message::InputToggleMidiRecording(node) => {
				self.arrangement.input_toggle_midi_recording(node);
			}
			Message::OutputChangeChannels(node, channels) => {
				self.arrangement.output_change_channels(node, channels);
			}
			Message::Freeze(node) => return Action::instruction(daw::Instruction::Freeze(node)),
			Message::FreezeDone(node, sample, pos) => {
				let id = sample.id;
				self.arrangement.add_sample(*sample);

				let track = self.arrangement.track_of(node).unwrap() + 1;
				let track_id = self.arrangement.insert_track(track);

				self.update_selection(|c| update_selection_insert_track(c, track));

				let clip = self.arrangement.add_audio_clip_from_sample(track, pos, id);
				self.playlist.get_mut().primary.insert((track, clip));

				for (outgoing, mix) in self.arrangement.node(node).outgoing.clone() {
					self.arrangement.connect(track_id, outgoing);
					self.arrangement.set_mix(track_id, outgoing, mix);
				}

				if self.arrangement.solo().is_some() {
					self.arrangement.track_toggle_solo(track_id);
				} else {
					self.arrangement.channel_toggle_enabled(node);
				}
			}
			Message::PlaylistAction(action) => {
				return self.handle_playlist_action(action, config, state);
			}
			Message::PianoRollAction(action) => self.handle_piano_roll_action(action),
			Message::ArrowUp(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					return self.handle_playlist_action(
						playlist::Action::Drag(Delta::Negative(1), Delta::Positive(BeatTime::ZERO)),
						config,
						state,
					);
				}
				Tab::Mixer => {}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Positive(MidiKey(1)),
						Delta::Positive(BeatTime::ZERO),
					));
				}
			},
			Message::ArrowDown(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					return self.handle_playlist_action(
						playlist::Action::Drag(Delta::Positive(1), Delta::Positive(BeatTime::ZERO)),
						config,
						state,
					);
				}
				Tab::Mixer => {}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Negative(MidiKey(1)),
						Delta::Positive(BeatTime::ZERO),
					));
				}
			},
			Message::ArrowLeft(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					let snap_step = state.grid.beats_snap_step(
						self.playlist.get_mut().scale,
						self.arrangement.transport(),
					);
					return self.handle_playlist_action(
						playlist::Action::Drag(Delta::Positive(0), Delta::Negative(snap_step)),
						config,
						state,
					);
				}
				Tab::Mixer => {
					self.select_prev();
					return scroll_into_view(
						"mixer",
						self.arrangement.node(self.selected).widget_id.clone(),
					)
					.into();
				}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					let snap_step = state.grid.beats_snap_step(
						self.playlist.get_mut().scale,
						self.arrangement.transport(),
					);
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Positive(MidiKey(0)),
						Delta::Negative(snap_step),
					));
				}
			},
			Message::ArrowRight(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					let snap_step = state.grid.beats_snap_step(
						self.playlist.get_mut().scale,
						self.arrangement.transport(),
					);
					return self.handle_playlist_action(
						playlist::Action::Drag(Delta::Positive(0), Delta::Positive(snap_step)),
						config,
						state,
					);
				}
				Tab::Mixer => {
					self.select_next();
					return scroll_into_view(
						"mixer",
						self.arrangement.node(self.selected).widget_id.clone(),
					)
					.into();
				}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					let snap_step = state.grid.beats_snap_step(
						self.playlist.get_mut().scale,
						self.arrangement.transport(),
					);
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Positive(MidiKey(0)),
						Delta::Positive(snap_step),
					));
				}
			},
			Message::TransposeOctUp(tab) => match tab {
				Tab::Playlist | Tab::Mixer => {}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Positive(MidiKey(12)),
						Delta::Positive(BeatTime::ZERO),
					));
				}
			},
			Message::TransposeOctDown(tab) => match tab {
				Tab::Playlist | Tab::Mixer => {}
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					self.handle_piano_roll_action(piano_roll::Action::Drag(
						Delta::Negative(MidiKey(12)),
						Delta::Positive(BeatTime::ZERO),
					));
				}
			},
			Message::Quantize(tab) => match tab {
				Tab::Playlist => {
					let playlist = self.playlist.get_mut();
					playlist.finish();
					let snap_step = state
						.grid
						.beats_snap_step(playlist.scale, self.arrangement.transport());
					for &(track, clip) in &playlist.primary {
						let pos = self.arrangement.tracks()[track].clips[clip]
							.start()
							.round(snap_step);

						self.arrangement.clip_move_to(track, clip, pos);
					}
				}
				Tab::Mixer => {}
				Tab::PianoRoll => {
					if let Some(clip) = self.midi_clip() {
						let piano_roll = self.piano_roll.get_mut();
						piano_roll.finish();
						let snap_step = state
							.grid
							.beats_snap_step(piano_roll.scale, self.arrangement.transport());
						for &note in &piano_roll.primary {
							let pos = self.arrangement.midi_patterns()[&clip.pattern].notes[note]
								.position
								.round(snap_step);

							self.arrangement
								.note_trim_end_to(clip.pattern, note, pos.end());
							self.arrangement
								.note_trim_start_to(clip.pattern, note, pos.start());
						}
					}
				}
			},
			Message::Join(tab) => match tab {
				Tab::Playlist | Tab::Mixer => {}
				Tab::PianoRoll => {
					if let Some(clip) = self.midi_clip() {
						let piano_roll = self.piano_roll.get_mut();
						piano_roll.finish();
						let mut sorted = piano_roll.primary.drain().collect::<Vec<_>>();
						sorted.sort_unstable();

						let mut i = 0;
						'outer: while i < sorted.len() {
							let note = sorted[i];
							i += 1;

							let pattern = &self.arrangement.midi_patterns()[&clip.pattern];

							let mut j = i;
							while j < sorted.len() {
								let other = sorted[j];
								j += 1;

								if pattern.notes[note].key != pattern.notes[other].key {
									continue;
								}

								let note_pos = pattern.notes[note].position;
								let other_pos = pattern.notes[other].position;

								if note_pos.start().max(other_pos.start())
									> note_pos.end().min(other_pos.end())
								{
									continue;
								}

								self.arrangement.note_trim_start_to(
									clip.pattern,
									note,
									note_pos.start().min(other_pos.start()),
								);

								self.arrangement.note_trim_end_to(
									clip.pattern,
									note,
									note_pos.end().max(other_pos.end()),
								);

								self.arrangement.remove_note(clip.pattern, other);

								i -= 1;
								j -= 1;

								sorted.remove(j);
								for other in &mut sorted[j..] {
									*other -= 1;
								}

								continue 'outer;
							}
						}

						piano_roll.primary.extend(sorted);
					}
				}
			},
			Message::SelectAll(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					self.playlist.get_mut().primary.extend(
						self.arrangement
							.tracks()
							.iter()
							.enumerate()
							.flat_map(|(t, track)| repeat(t).zip(0..track.clips.len())),
					);
				}
				Tab::Mixer => {}
				Tab::PianoRoll => {
					if let Some(clip) = self.midi_clip() {
						self.piano_roll.get_mut().finish();
						self.piano_roll
							.get_mut()
							.primary
							.extend(0..self.arrangement.midi_patterns()[&clip.pattern].notes.len());
					}
				}
			},
			Message::SelectInverse(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					for (t, track) in self.arrangement.tracks().iter().enumerate() {
						for c in 0..track.clips.len() {
							if !self.playlist.get_mut().primary.insert((t, c)) {
								self.playlist.get_mut().primary.remove(&(t, c));
							}
						}
					}
				}
				Tab::Mixer => {}
				Tab::PianoRoll => {
					if let Some(clip) = self.midi_clip() {
						self.piano_roll.get_mut().finish();
						for note in 0..self.arrangement.midi_patterns()[&clip.pattern].notes.len() {
							if !self.piano_roll.get_mut().primary.insert(note) {
								self.piano_roll.get_mut().primary.remove(&note);
							}
						}
					}
				}
			},
			Message::Escape(tab) => {
				self.arrangement.set_audio_preview(None);
				self.clear(tab);
			}
			Message::ToggleEnabled(tab) => match tab {
				Tab::Playlist => {
					if self.arrangement.node(self.selected).ty == NodeType::Track {
						return self.update(
							Message::TrackToggleEnabled(self.selected),
							config,
							state,
						);
					}
				}
				Tab::Mixer => match self.arrangement.node(self.selected).ty {
					NodeType::Master | NodeType::Channel => {
						return self.update(
							Message::ChannelToggleEnabled(self.selected),
							config,
							state,
						);
					}
					NodeType::Track => {
						return self.update(
							Message::TrackToggleEnabled(self.selected),
							config,
							state,
						);
					}
				},
				Tab::PianoRoll => {}
			},
			Message::ToggleSolo(tab) => match tab {
				Tab::Playlist | Tab::Mixer => match self.arrangement.node(self.selected).ty {
					NodeType::Master | NodeType::Channel => {}
					NodeType::Track => {
						return self.update(Message::TrackToggleSolo(self.selected), config, state);
					}
				},
				Tab::PianoRoll => {}
			},
			Message::Duplicate(tab) => match tab {
				Tab::Playlist => {
					if let Some(delta) = self
						.playlist
						.get_mut()
						.primary
						.iter()
						.map(|&(track, clip)| self.arrangement.tracks()[track].clips[clip])
						.map(|clip| (clip.start(), clip.end(self.arrangement.transport())))
						.reduce(|old, new| (old.0.min(new.0), old.1.max(new.1)))
					{
						self.playlist.get_mut().finish();
						return Action::batch([
							self.handle_playlist_action(playlist::Action::Clone, config, state),
							self.handle_playlist_action(
								playlist::Action::Drag(
									Delta::Positive(0),
									Delta::Positive(delta.1 - delta.0),
								),
								config,
								state,
							),
						]);
					} else if self.arrangement.node(self.selected).ty == NodeType::Track {
						return self.update(Message::TrackDuplicate(self.selected), config, state);
					}
				}
				Tab::Mixer => match self.arrangement.node(self.selected).ty {
					NodeType::Master => {}
					NodeType::Channel => {
						return self.update(
							Message::ChannelDuplicate(self.selected),
							config,
							state,
						);
					}
					NodeType::Track => {
						return self.update(Message::TrackDuplicate(self.selected), config, state);
					}
				},
				Tab::PianoRoll => {
					if let Some(clip) = self.midi_clip()
						&& let Some(delta) = self
							.piano_roll
							.get_mut()
							.primary
							.iter()
							.map(|&note| {
								self.arrangement.midi_patterns()[&clip.pattern].notes[note].position
							})
							.reduce(|old, new| {
								BeatRange::new(
									old.start().min(new.start()),
									old.end().max(new.end()),
								)
							}) {
						self.piano_roll.get_mut().finish();
						self.handle_piano_roll_action(piano_roll::Action::Clone);
						self.handle_piano_roll_action(piano_roll::Action::Drag(
							Delta::Positive(MidiKey(0)),
							Delta::Positive(delta.len()),
						));
					}
				}
			},
			Message::Delete(tab) => match tab {
				Tab::Playlist => {
					self.playlist.get_mut().finish();
					if !self.playlist.get_mut().primary.is_empty() {
						return self.handle_playlist_action(
							playlist::Action::Delete,
							config,
							state,
						);
					} else if self.arrangement.node(self.selected).ty == NodeType::Track {
						return self.update(Message::TrackRemove(self.selected), config, state);
					}
				}
				Tab::Mixer => match self.arrangement.node(self.selected).ty {
					NodeType::Master => {}
					NodeType::Channel => {
						return self.update(Message::ChannelRemove(self.selected), config, state);
					}
					NodeType::Track => {
						return self.update(Message::TrackRemove(self.selected), config, state);
					}
				},
				Tab::PianoRoll => {
					self.piano_roll.get_mut().finish();
					self.handle_piano_roll_action(piano_roll::Action::Delete);
				}
			},
			Message::Invert(tab) => match tab {
				Tab::Playlist => {
					let playlist = self.playlist.get_mut();
					playlist.finish();
					return self.handle_playlist_action(
						playlist::Action::InvertPolarity,
						config,
						state,
					);
				}
				Tab::Mixer => {
					let node = self.arrangement.node(self.selected);
					return self.update(
						Message::ChannelVolumeChanged(self.selected, -node.utility.volume),
						config,
						state,
					);
				}
				Tab::PianoRoll => {}
			},
			Message::Reverse(tab) => match tab {
				Tab::Playlist => {
					let playlist = self.playlist.get_mut();
					playlist.finish();
					for &(track, clip) in &playlist.primary {
						self.arrangement.clip_reverse(track, clip);
					}
				}
				Tab::Mixer | Tab::PianoRoll => {}
			},
			Message::Normalize(tab) => match tab {
				Tab::Playlist => {
					let playlist = self.playlist.get_mut();
					playlist.finish();
					for &(track, clip) in &playlist.primary {
						self.arrangement.clip_normalize(track, clip);
					}
				}
				Tab::Mixer | Tab::PianoRoll => {}
			},
			Message::OnDrag(split_at) => state.plugins_pane_split_at = split_at,
			Message::OnDragEnd => state.write(),
			Message::OnDoubleClick => {
				return Action::batch([
					self.update(Message::OnDrag(DEFAULT_SPLIT_WIDTH), config, state),
					self.update(Message::OnDragEnd, config, state),
				]);
			}
		}

		Action::none()
	}

	fn handle_playlist_action(
		&mut self,
		action: playlist::Action,
		config: &Config,
		state: &mut State,
	) -> Action<daw::Instruction, Message> {
		let playlist::State {
			primary,
			secondary,
			position,
			scale,
			..
		} = self.playlist.get_mut();

		match action {
			playlist::Action::Pan(pos_diff, visible) => {
				let old_position = *position;
				*position += pos_diff;
				position.x = position.x.max(0.0);
				position.y = position
					.y
					.clamp(0.0, 0f32.max(old_position.y + visible - scale.y));
			}
			playlist::Action::Zoom(scale_diff, cursor, visible) => {
				let old_scale = *scale;
				*scale += scale_diff;
				scale.x = scale.x.clamp(-15.0, 0.0);
				scale.y = scale.y.clamp(25.0, 165.0);

				let pos_diff = Vector::new(
					(cursor.x + position.x) * ((old_scale.x - scale.x).exp2() - 1.0),
					(cursor.y + position.y) * ((scale.y / old_scale.y) - 1.0),
				);

				return self.handle_playlist_action(
					playlist::Action::Pan(pos_diff, visible),
					config,
					state,
				);
			}
			playlist::Action::Add(info, track, pos) => {
				return if let Some((path, kind)) = info {
					if kind == FileKind::Midi {
						self.loading += 1;
						let transport = *self.arrangement.transport();
						Task::future(unblock(move || MidiPattern::from_midi(&path, &transport)))
							.then(move |pattern| {
								if let Some(pattern) = pattern {
									let id = pattern.id;
									Task::done(Message::MidiPatternLoaded(Some(Box::new(pattern))))
										.chain(Task::done(Message::MidiClipAdd(id, track, pos)))
								} else {
									Task::done(Message::MidiPatternLoaded(None))
								}
							})
							.into()
					} else if let Some(sample) = self
						.arrangement
						.samples()
						.values()
						.find(|sample| sample.path == path)
					{
						self.update(Message::AudioClipAdd(sample.id, track, pos), config, state)
					} else {
						self.loading += 1;
						Task::future(unblock(|| Sample::new(path)))
							.then(move |sample| {
								if let Some(sample) = sample {
									let id = sample.id;
									Task::done(Message::SampleLoaded(Some(Box::new(sample))))
										.chain(Task::done(Message::AudioClipAdd(id, track, pos)))
								} else {
									Task::done(Message::SampleLoaded(None))
								}
							})
							.into()
					}
				} else {
					self.loading += 1;
					let pattern = MidiPattern::from_notes(Vec::new(), "MIDI Pattern");
					let id = pattern.id;
					Action::batch([
						self.update(
							Message::MidiPatternLoaded(Some(Box::new(pattern))),
							config,
							state,
						),
						self.update(Message::MidiClipAdd(id, track, pos), config, state),
					])
				};
			}
			playlist::Action::Open(track, clip) => {
				if self.midi_clip != Some((track, clip)) {
					self.midi_clip = Some((track, clip));
					self.piano_roll.get_mut().clear();
				}
				return Action::instruction(daw::Instruction::Message(daw::Message::TopPane(
					Tab::PianoRoll,
				)));
			}
			playlist::Action::Clone => {
				let mut sorted = primary.drain().collect::<Vec<_>>();
				sorted.sort_unstable_by_key(|&(_, c)| c);
				for (track, clip) in sorted {
					primary.insert((track, self.arrangement.duplicate_clip(track, clip)));
				}
			}
			playlist::Action::Drag(track_diff, pos_diff) => {
				let track_diff = match track_diff {
					Delta::Positive(0) | Delta::Negative(0) => track_diff,
					Delta::Negative(n) => Delta::Negative(
						n.min(primary.iter().map(|&(t, _)| t).min().unwrap_or_default()),
					),
					Delta::Positive(n) => Delta::Positive(n.min(
						self.arrangement.tracks().len()
							- primary.iter().map(|&(t, _)| t).max().unwrap_or_default()
							- 1,
					)),
				};

				let pos_diff = match pos_diff {
					Delta::Positive(..) | Delta::Negative(BeatTime::ZERO) => pos_diff,
					Delta::Negative(n) => Delta::Negative(
						n.min(
							primary
								.iter()
								.map(|&(t, c)| self.arrangement.tracks()[t].clips[c].start())
								.min()
								.unwrap_or_default(),
						),
					),
				};

				let mut sorted = primary.iter().copied().collect::<Vec<_>>();
				match track_diff {
					Delta::Positive(0) | Delta::Negative(0) => {}
					Delta::Negative(..) => sorted.sort_unstable_by_key(|&(t, c)| (t, Reverse(c))),
					Delta::Positive(..) => {
						sorted.sort_unstable_by_key(|&(t, c)| (Reverse(t), Reverse(c)));
					}
				}

				for (track, clip) in sorted {
					let pos = self.arrangement.tracks()[track].clips[clip].start();
					self.arrangement.clip_move_to(track, clip, pos + pos_diff);

					let new_clip =
						self.arrangement
							.clip_switch_track(track, clip, track + track_diff);

					self.update_selection(|c| {
						update_selection_move_clip(c, track, clip, track + track_diff, new_clip)
					});
				}
			}
			playlist::Action::TrimStart(pos_diff) => {
				for &(track, clip) in &*primary {
					let pos = self.arrangement.tracks()[track].clips[clip].start();
					self.arrangement
						.clip_trim_start_to(track, clip, pos + pos_diff);
				}
			}
			playlist::Action::TrimEnd(pos_diff) => {
				for &(track, clip) in &*primary {
					let pos = self.arrangement.tracks()[track].clips[clip]
						.end(self.arrangement.transport());
					self.arrangement
						.clip_trim_end_to(track, clip, pos + pos_diff);
				}
			}
			playlist::Action::InvertPolarity => {
				for &(track, clip) in &*primary {
					if let generic_daw_core::Clip::Audio(audio) =
						&self.arrangement.tracks()[track].clips[clip]
					{
						self.arrangement
							.clip_volume_changed(track, clip, -audio.volume);
					}
				}
			}
			playlist::Action::DragVolume(vol_diff) => {
				let vol_diff = db_to_amp(vol_diff);
				for &(track, clip) in &*primary {
					if let generic_daw_core::Clip::Audio(audio) =
						&self.arrangement.tracks()[track].clips[clip]
					{
						self.arrangement
							.clip_volume_changed(track, clip, audio.volume * vol_diff);
					}
				}
			}
			playlist::Action::FadeStartLen(pos_diff) => {
				let pos_diff =
					pos_diff.map(|pos_diff| pos_diff.to_seconds_time(self.arrangement.transport()));

				for &(track, clip) in &*primary {
					if let generic_daw_core::Clip::Audio(audio) =
						&self.arrangement.tracks()[track].clips[clip]
					{
						self.arrangement.clip_fade_start_len(
							track,
							clip,
							audio.fade_start.len + pos_diff,
						);
					}
				}
			}
			playlist::Action::FadeStartP(p) => {
				for &(track, clip) in &*primary {
					self.arrangement
						.clip_fade_start_p(track, clip, Point { x: p.x, y: p.y });
				}
			}
			playlist::Action::FadeStartToggleSymmetric => {
				for &(track, clip) in &*primary {
					self.arrangement
						.clip_fade_start_toggle_symmetric(track, clip);
				}
			}
			playlist::Action::FadeEndLen(pos_diff) => {
				let pos_diff =
					pos_diff.map(|pos_diff| pos_diff.to_seconds_time(self.arrangement.transport()));

				for &(track, clip) in &*primary {
					if let generic_daw_core::Clip::Audio(audio) =
						&self.arrangement.tracks()[track].clips[clip]
					{
						self.arrangement.clip_fade_end_len(
							track,
							clip,
							audio.fade_end.len + pos_diff,
						);
					}
				}
			}
			playlist::Action::FadeEndP(p) => {
				for &(track, clip) in &*primary {
					self.arrangement
						.clip_fade_end_p(track, clip, Point { x: p.x, y: p.y });
				}
			}
			playlist::Action::FadeEndToggleSymmetric => {
				for &(track, clip) in &*primary {
					self.arrangement.clip_fade_end_toggle_symmetric(track, clip);
				}
			}
			playlist::Action::StretchStart(pos_diff) => {
				for &(track, clip) in &*primary {
					let pos = self.arrangement.tracks()[track].clips[clip].start();
					self.arrangement
						.clip_stretch_start_to(track, clip, pos + pos_diff);
				}
			}
			playlist::Action::StretchEnd(pos_diff) => {
				for &(track, clip) in &*primary {
					let pos = self.arrangement.tracks()[track].clips[clip]
						.end(self.arrangement.transport());
					self.arrangement
						.clip_stretch_end_to(track, clip, pos + pos_diff);
				}
			}
			playlist::Action::SplitAt(mut pos) => {
				let mut sorted = primary
					.drain()
					.filter(|&(track, clip)| {
						(self.arrangement.tracks()[track].clips[clip].start()
							..=self.arrangement.tracks()[track].clips[clip]
								.end(self.arrangement.transport()))
							.contains(&pos)
					})
					.collect::<Vec<_>>();
				sorted.sort_unstable_by_key(|&(_, c)| c);

				for (track, lhs) in sorted {
					let clip = self.arrangement.tracks()[track].clips[lhs];
					if clip.end(self.arrangement.transport()) == pos {
						primary.insert((track, lhs));
					} else if clip.start() == pos {
						secondary.insert((track, lhs));
					} else if clip.len(self.arrangement.transport()) > BeatTime::TICK {
						let start = clip.start() + BeatTime::TICK;
						let end = clip.end(self.arrangement.transport()) - BeatTime::TICK;
						pos = pos.clamp(start, end);
						let rhs = self.arrangement.duplicate_clip(track, lhs);
						self.arrangement
							.clip_fade_end_len(track, lhs, SecondsTime::ZERO);
						self.arrangement.clip_trim_end_to(track, lhs, pos);
						self.arrangement
							.clip_fade_start_len(track, rhs, SecondsTime::ZERO);
						self.arrangement.clip_trim_start_to(track, rhs, pos);
						primary.insert((track, lhs));
						secondary.insert((track, rhs));
					}
				}
			}
			playlist::Action::DragSplit(pos) => {
				let mut clamped = HashMap::new();

				for &(track, lhs) in &*primary {
					let new = self.arrangement.tracks()[track].clips[lhs].start() + BeatTime::TICK;

					clamped
						.entry(track)
						.and_modify(|old| *old = new.max(*old))
						.or_insert_with(|| new.max(pos));
				}

				for &(track, rhs) in &*secondary {
					let new = self.arrangement.tracks()[track].clips[rhs]
						.end(self.arrangement.transport())
						- BeatTime::TICK;

					clamped
						.entry(track)
						.and_modify(|old| *old = new.min(*old))
						.or_insert_with(|| new.min(pos));
				}

				for &(track, lhs) in &*primary {
					self.arrangement
						.clip_trim_end_to(track, lhs, clamped[&track]);
				}

				for &(track, rhs) in &*secondary {
					self.arrangement
						.clip_trim_start_to(track, rhs, clamped[&track]);
				}
			}
			playlist::Action::DragSlip(pos_diff) => {
				for &(track, clip) in &*primary {
					let pos = self.arrangement.tracks()[track].clips[clip]
						.offset(self.arrangement.transport());
					self.arrangement.clip_slip_to(track, clip, pos + pos_diff);
				}
			}
			playlist::Action::Delete => {
				let mut sorted = primary.drain().collect::<Vec<_>>();
				sorted.sort_unstable_by_key(|&(_, c)| Reverse(c));
				for (track, clip) in sorted {
					self.update_selection(|c| update_selection_delete_clip(c, track, clip));

					let clip = self.arrangement.remove_clip(track, clip);
					self.arrangement.gc(clip);
				}
			}
		}

		Action::none()
	}

	fn handle_piano_roll_action(&mut self, action: piano_roll::Action) {
		let Some(clip) = self.midi_clip() else {
			return;
		};

		let piano_roll::State {
			primary,
			secondary,
			position,
			scale,
			..
		} = self.piano_roll.get_mut();

		match action {
			piano_roll::Action::Pan(pos_diff, height, visible) => {
				let old_position = *position;
				*position += pos_diff;
				position.x = position.x.max(0.0);
				position.y = position.y.clamp(0.0, old_position.y + visible - height);
			}
			piano_roll::Action::Zoom(scale_diff, cursor, height, visible) => {
				let old_scale = *scale;
				*scale += scale_diff;
				scale.x = scale.x.clamp(-15.0, 0.0);
				scale.y = scale.y.clamp(LINE_HEIGHT, 2.0 * LINE_HEIGHT);

				let pos_diff = Vector::new(
					(cursor.x + position.x) * ((old_scale.x - scale.x).exp2() - 1.0),
					(cursor.y + position.y) * ((scale.y / old_scale.y) - 1.0),
				);

				self.handle_piano_roll_action(piano_roll::Action::Pan(pos_diff, height, visible));
			}
			piano_roll::Action::Add(key, pos) => {
				let note = self.arrangement.add_note(
					clip.pattern,
					MidiNote {
						key,
						velocity: 1.0,
						position: BeatRange::new(pos, pos + BeatTime::BEAT),
						id: MidiNoteId::unique(),
					},
				);
				self.piano_roll.get_mut().primary.insert(note);
			}
			piano_roll::Action::Clone => {
				let mut sorted = primary.drain().collect::<Vec<_>>();
				sorted.sort_unstable();
				for note in sorted {
					primary.insert(self.arrangement.duplicate_note(clip.pattern, note));
				}
			}
			piano_roll::Action::Drag(key_diff, pos_diff) => {
				let key_diff = match key_diff {
					Delta::Positive(MidiKey(0)) | Delta::Negative(MidiKey(0)) => key_diff,
					Delta::Negative(n) => Delta::Negative(
						n.min(MidiKey(
							primary
								.iter()
								.map(|&n| {
									self.arrangement.midi_patterns()[&clip.pattern].notes[n].key
								})
								.min()
								.map_or_default(|key| key.0),
						)),
					),
					Delta::Positive(n) => Delta::Positive(
						n.min(MidiKey(
							128 - primary
								.iter()
								.map(|&n| {
									self.arrangement.midi_patterns()[&clip.pattern].notes[n].key
								})
								.max()
								.map_or_default(|key| key.0)
								- 1,
						)),
					),
				};

				let pos_diff = match pos_diff {
					Delta::Positive(..) | Delta::Negative(BeatTime::ZERO) => pos_diff,
					Delta::Negative(n) => Delta::Negative(
						n.min(
							primary
								.iter()
								.map(|&n| {
									self.arrangement.midi_patterns()[&clip.pattern].notes[n]
										.position
										.start()
								})
								.min()
								.unwrap_or_default(),
						),
					),
				};

				for &note in &*primary {
					let pos = self.arrangement.midi_patterns()[&clip.pattern].notes[note]
						.position
						.start();
					self.arrangement
						.note_move_to(clip.pattern, note, pos + pos_diff);

					let key = self.arrangement.midi_patterns()[&clip.pattern].notes[note].key;
					self.arrangement
						.note_change_key(clip.pattern, note, key + key_diff);
				}
			}
			piano_roll::Action::TrimStart(pos_diff) => {
				for &note in &*primary {
					let pos = self.arrangement.midi_patterns()[&clip.pattern].notes[note]
						.position
						.start();
					self.arrangement
						.note_trim_start_to(clip.pattern, note, pos + pos_diff);
				}
			}
			piano_roll::Action::TrimEnd(pos_diff) => {
				for &note in &*primary {
					let pos = self.arrangement.midi_patterns()[&clip.pattern].notes[note]
						.position
						.end();
					self.arrangement
						.note_trim_end_to(clip.pattern, note, pos + pos_diff);
				}
			}
			piano_roll::Action::SplitAt(mut pos) => {
				let mut sorted = primary
					.drain()
					.filter(|&lhs| {
						let note = self.arrangement.midi_patterns()[&clip.pattern].notes[lhs];
						(note.position.start()..=note.position.end()).contains(&pos)
					})
					.collect::<Vec<_>>();
				sorted.sort_unstable();

				for lhs in sorted {
					let note = self.arrangement.midi_patterns()[&clip.pattern].notes[lhs];
					if note.position.end() == pos {
						primary.insert(lhs);
					} else if note.position.start() == pos {
						secondary.insert(lhs);
					} else if note.position.len() > BeatTime::TICK {
						let start = note.position.start() + BeatTime::TICK;
						let end = note.position.end() - BeatTime::TICK;
						pos = pos.clamp(start, end);
						let rhs = self.arrangement.duplicate_note(clip.pattern, lhs);
						self.arrangement.note_trim_end_to(clip.pattern, lhs, pos);
						self.arrangement.note_trim_start_to(clip.pattern, rhs, pos);
						primary.insert(lhs);
						secondary.insert(rhs);
					}
				}
			}
			piano_roll::Action::DragSplit(pos) => {
				let mut clamped = HashMap::new();

				for &lhs in &*primary {
					let note = self.arrangement.midi_patterns()[&clip.pattern].notes[lhs];
					let new = note.position.start() + BeatTime::TICK;

					clamped
						.entry(note.key)
						.and_modify(|old| *old = new.max(*old))
						.or_insert_with(|| new.max(pos));
				}

				for &rhs in &*secondary {
					let note = self.arrangement.midi_patterns()[&clip.pattern].notes[rhs];
					let new = note.position.end() - BeatTime::TICK;

					clamped
						.entry(note.key)
						.and_modify(|old| *old = new.min(*old))
						.or_insert_with(|| new.min(pos));
				}

				for &lhs in &*primary {
					let note = self.arrangement.midi_patterns()[&clip.pattern].notes[lhs];
					self.arrangement
						.note_trim_end_to(clip.pattern, lhs, clamped[&note.key]);
				}

				for &rhs in &*secondary {
					let note = self.arrangement.midi_patterns()[&clip.pattern].notes[rhs];
					self.arrangement
						.note_trim_start_to(clip.pattern, rhs, clamped[&note.key]);
				}
			}
			piano_roll::Action::DragVelocity(val) => {
				for &note in &*primary {
					self.arrangement
						.note_change_velocity(clip.pattern, note, val);
				}
			}
			piano_roll::Action::Delete => {
				let mut sorted = primary.drain().collect::<Vec<_>>();
				sorted.sort_unstable_by_key(|&n| Reverse(n));
				for note in sorted {
					self.arrangement.remove_note(clip.pattern, note);
				}
			}
		}
	}

	pub fn view<'a>(&'a self, tab: Tab, state: &'a State) -> Element<'a, Message> {
		match tab {
			Tab::Playlist => self.view_playlist(state),
			Tab::Mixer => self.view_mixer(state),
			Tab::PianoRoll => self.view_piano_roll(state),
		}
	}

	fn view_playlist<'a>(&'a self, state: &'a State) -> Element<'a, Message> {
		Seeker::new(
			self.arrangement.transport(),
			self.arrangement.stop_pos(),
			&state.grid,
			self.playlist.borrow().position,
			self.playlist.borrow().scale,
			column![
				sweeten::column(
					self.arrangement
						.tracks()
						.iter()
						.enumerate()
						.map(|(i, track)| {
							let node = self.arrangement.node(track.id);

							let enabled = node.enabled
								&& self.arrangement.solo().is_none_or(|solo| solo == node.id);

							let soloed = self.arrangement.solo() == Some(node.id);

							let button_style = |cond: bool| {
								if !enabled {
									button::secondary
								} else if cond {
									button::warning
								} else {
									button::primary
								}
							};

							SelectArea::new(
								container(row![
									mouse_area(center_y(grip_vertical()))
										.interaction(Interaction::Grab),
									opaque(
										mouse_area(ContextMenu::new(
											row![
												column![
													row![
														PeakMeter::new(&node.peaks[0])
															.enabled(enabled),
														PeakMeter::new(&node.peaks[1])
															.enabled(enabled),
													]
													.spacing(2),
													container(space().width(28).height(2)).style(
														container_with_radius(
															if node.polyphony > 0 {
																container::primary
															} else {
																container::secondary
															},
															border::bottom(f32::INFINITY),
														)
													)
												]
												.spacing(2),
												row![
													row![
														rule::vertical(1),
														column![
															center_y(
																text_input(
																	format!("Track {}", i + 1),
																	&*node.name
																)
																.on_input(|name| {
																	Message::ChannelNameChanged(
																		node.id,
																		name.into(),
																	)
																})
																.width(55)
																.padding(0)
																.size(13)
																.align_x(Center)
																.style(text_input_transparent)
															)
															.height(35),
															(self.playlist.borrow().scale.y
																>= 85.0)
																.then(|| track.inputs_toolbar(
																	enabled,
																	self.arrangement.transport()
																)),
														]
														.spacing(5),
														rule::vertical(1),
													]
													.spacing(5)
													.height(Shrink),
													(self.playlist.borrow().scale.y >= 45.0).then(
														|| column![
															ContextMenu::new(
																Knob::new(
																	0.0..=MAX_VOL,
																	node.utility
																		.volume
																		.abs()
																		.cbrt(),
																	|v| {
																		Message::ChannelVolumeChanged(
																		node.id,
																		v.powi(3).copysign(
																			node.utility.volume,
																		),
																	)
																	}
																)
																.default(1.0)
																.radius(19.44444)
																.enabled(enabled)
																.tooltip(format_db(
																	node.utility.volume
																)),
																|| node.volume_context_menu(
																	Tab::Playlist
																)
															),
															node.pan_knob(19.44444, enabled),
														]
														.align_x(Center)
														.spacing(5)
														.wrap()
													),
													column![
														column![
															icon_button(
																x(),
																if enabled {
																	button::danger
																} else {
																	button::secondary
																}
															)
															.on_press(
																Message::TrackRemove(node.id)
															),
															text_icon_button(
																"M",
																button_style(soloed)
															)
															.on_press(
																Message::TrackToggleEnabled(
																	node.id
																)
															)
														]
														.spacing(5)
														.wrap(),
														column![
															text_icon_button(
																"S",
																button_style(soloed)
															)
															.on_press(Message::TrackToggleSolo(
																node.id
															)),
															icon_button(
																snowflake(),
																button_style(false)
															)
															.on_press_maybe(enabled.then_some(
																Message::Freeze(node.id)
															)),
														]
														.spacing(5)
														.wrap(),
													]
													.spacing(5)
													.wrap(),
												]
												.spacing(5),
											]
											.padding(padding::all(5).left(0))
											.spacing(5),
											|| node.main_context_menu(Tab::Playlist)
										))
										.interaction(Interaction::Pointer)
									)
								])
								.height(self.playlist.borrow().scale.y)
								.style(container_with_radius(
									selectable_box(weakest_bordered_box, node.id == self.selected),
									border::left(5),
								)),
							)
							.on_select_maybe(
								(node.id != self.selected)
									.then_some(Message::ChannelSelect(node.id)),
							)
							.into()
						})
				)
				.on_drag(Message::TrackMove)
				.style(sweeten_column_with_radius(
					sweeten_column_style,
					border::left(5)
				)),
				container(
					button(plus().size(LINE_HEIGHT + 6.0))
						.padding(5)
						.style(button_with_radius(button::primary, f32::INFINITY))
						.on_press(Message::TrackAdd),
				)
				.padding(padding::right(5))
			]
			.spacing(5)
			.align_x(Center),
			Playlist::new(
				&self.playlist,
				self.arrangement.transport(),
				&state.grid,
				self.arrangement
					.tracks()
					.iter()
					.enumerate()
					.map(|(t, track)| {
						let node = self.arrangement.node(track.id);

						let enabled = node.enabled
							&& self.arrangement.solo().is_none_or(|solo| solo == node.id);

						Track::new(
							track
								.clips
								.iter()
								.enumerate()
								.map(|(c, clip)| match clip {
									generic_daw_core::Clip::Audio(clip) => Clip::new(
										AudioClipRef {
											sample: &self.arrangement.samples()[&clip.sample],
											clip,
											index: (t, c),
										},
										&self.playlist,
										self.arrangement.transport(),
										&state.grid,
										enabled,
										Message::PlaylistAction,
									),
									generic_daw_core::Clip::Midi(clip) => Clip::new(
										MidiClipRef {
											pattern: &self.arrangement.midi_patterns()
												[&clip.pattern],
											clip,
											index: (t, c),
										},
										&self.playlist,
										self.arrangement.transport(),
										&state.grid,
										enabled,
										Message::PlaylistAction,
									),
								})
								.chain(track.audio_recording.as_ref().map(|recording| {
									Clip::new(
										recording,
										&self.playlist,
										self.arrangement.transport(),
										&state.grid,
										enabled,
										Message::PlaylistAction,
									)
								}))
								.chain(track.midi_recording.as_ref().map(|recording| {
									Clip::new(
										recording,
										&self.playlist,
										self.arrangement.transport(),
										&state.grid,
										enabled,
										Message::PlaylistAction,
									)
								})),
						)
					}),
				Message::PlaylistAction,
			),
			Message::SeekTo,
			Message::SetLoopMarker,
			|pos_diff, _, visible| {
				Message::PlaylistAction(playlist::Action::Pan(pos_diff, visible))
			},
			|scale_diff, cursor, _, visible| {
				Message::PlaylistAction(playlist::Action::Zoom(scale_diff, cursor, visible))
			},
		)
		.into()
	}

	fn view_mixer<'a>(&'a self, state: &'a State) -> Element<'a, Message> {
		let node = self.arrangement.node(self.selected);

		let enabled = node.enabled
			&& (node.ty != NodeType::Track
				|| self.arrangement.solo().is_none_or(|solo| solo == node.id));

		Split::new(
			row![
				self.view_channel(self.arrangement.master(), "M", None),
				(!self.arrangement.tracks().is_empty()).then(|| rule::vertical(1)),
				scrollable(
					row![
						(!self.arrangement.tracks().is_empty()).then(|| sweeten::row(
							self.arrangement
								.tracks()
								.iter()
								.enumerate()
								.map(|(i, track)| self.view_channel(
									self.arrangement.node(track.id),
									format!("T{}", i + 1),
									Some(track)
								))
						)
						.on_drag(Message::TrackMove)
						.style(sweeten_row_with_radius(sweeten_row_style, border::top(5)))
						.spacing(5)),
						(!self.arrangement.channels().is_empty()).then(|| rule::vertical(1)),
						(!self.arrangement.channels().is_empty()).then(|| sweeten::row(
							self.arrangement
								.channels()
								.iter()
								.enumerate()
								.map(|(i, channel)| self.view_channel(
									self.arrangement.node(channel.id),
									format!("C{}", i + 1),
									None
								))
						)
						.on_drag(Message::ChannelMove)
						.style(sweeten_row_with_radius(sweeten_row_style, border::top(5)))
						.spacing(5)),
						button(plus().size(LINE_HEIGHT + 6.0))
							.padding(5)
							.style(button_with_radius(button::primary, f32::INFINITY))
							.on_press(Message::ChannelAdd)
					]
					.height(Fill)
					.align_y(Center)
					.spacing(5),
				)
				.id("mixer")
				.direction(scrollable::Direction::Horizontal(
					scrollable::Scrollbar::hidden(),
				))
			]
			.spacing(5)
			.width(Fill.min(MIN_SPLIT_WIDTH)),
			scrollable(
				column![
					sweeten::column(node.plugins.iter().enumerate().map(|(i, plugin)| {
						let button_style = |cond: bool| {
							if !plugin.active || !enabled {
								button::secondary
							} else if cond {
								button::warning
							} else {
								button::primary
							}
						};

						row![
							opaque(ContextMenu::new(
								row![
									ContextMenu::new(
										Knob::new(0.0..=1.0, plugin.mix.abs(), move |mix| {
											Message::PluginMixChanged(
												self.selected,
												i,
												mix.copysign(plugin.mix),
											)
										})
										.radius(19.44444)
										.enabled(plugin.active && enabled)
										.tooltip(format_mix(plugin.mix)),
										move || container(column![
											menu_entry(rotate_ccw(), "Reset", "Ctrl-Click")
												.on_press(Message::PluginMixChanged(
													self.selected,
													i,
													1f32.copysign(plugin.mix)
												)),
											container(rule::horizontal(1))
												.padding(padding::horizontal(5)),
											menu_entry(arrow_up_down(), "Invert polarity", "")
												.on_press(Message::PluginMixChanged(
													self.selected,
													i,
													-plugin.mix
												)),
										])
										.width(160)
										.style(container_with_radius(weaker_bordered_box, 5))
										.into(),
									),
									button(
										text(&*plugin.descriptor.name)
											.wrapping(text::Wrapping::None)
											.ellipsis(text::Ellipsis::End)
									)
									.padding((35.0 - LINE_HEIGHT) / 2.0)
									.style(button_with_radius(button_style(false), border::left(5)))
									.width(Fill)
									.on_press(Message::PluginShow(plugin.id)),
									column![
										icon_button(
											if plugin.active && !node.bypassed {
												power()
											} else {
												power_off()
											},
											button_style(node.bypassed)
										)
										.on_press(Message::PluginToggleActive(self.selected, i)),
										icon_button(
											x(),
											if plugin.active && enabled {
												button::danger
											} else {
												button::secondary
											}
										)
										.on_press(Message::PluginRemove(self.selected, i)),
									]
									.spacing(5),
								]
								.align_y(Center)
								.spacing(5),
								move || {
									container(column![
										menu_entry(copy(), "Duplicate", "")
											.on_press(Message::PluginDuplicate(self.selected, i)),
										container(rule::horizontal(1))
											.padding(padding::horizontal(5)),
										menu_entry(arrow_up_down(), "Invert polarity", "")
											.on_press(Message::PluginMixChanged(
												self.selected,
												i,
												-plugin.mix
											)),
									])
									.width(160)
									.style(container_with_radius(weaker_bordered_box, 5))
									.into()
								},
							)),
							mouse_area(
								container(grip_vertical())
									.center_y(LINE_HEIGHT + 14.0)
									.style(container_with_radius(
										weak_bordered_box,
										border::right(5)
									))
							)
							.interaction(Interaction::Grab),
						]
						.align_y(Center)
						.spacing(5)
						.into()
					}))
					.spacing(5)
					.on_drag(|node| Message::PluginMove(self.selected, node))
					.style(sweeten_column_with_radius(sweeten_column_style, 5)),
					button(plus().size(LINE_HEIGHT + 6.0))
						.padding(5)
						.style(button_with_radius(button::primary, f32::INFINITY))
						.on_press(Message::PluginPicker)
				]
				.width(Fill)
				.align_x(Center)
				.spacing(5),
			)
			.direction(scrollable::Direction::Vertical(
				scrollable::Scrollbar::hidden(),
			))
			.width(Fill.min(MIN_SPLIT_WIDTH)),
			state.plugins_pane_split_at,
		)
		.on_drag(Message::OnDrag)
		.on_drag_end(Message::OnDragEnd)
		.on_double_click(Message::OnDoubleClick)
		.strategy(Strategy::End)
		.focus_delay(Duration::ZERO)
		.style(split_style)
		.into()
	}

	fn view_channel<'a>(
		&'a self,
		node: &'a Node,
		placeholder: impl text::IntoFragment<'a>,
		track: Option<&'a track::Track>,
	) -> Element<'a, Message> {
		let enabled = node.enabled
			&& (node.ty != NodeType::Track
				|| self.arrangement.solo().is_none_or(|solo| solo == node.id));

		let soloed = self.arrangement.solo() == Some(node.id);

		let button_style = |cond: bool| {
			if !enabled {
				button::secondary
			} else if cond {
				button::warning
			} else {
				button::primary
			}
		};

		SelectArea::new(
			container(column![
				mouse_area(center_x(grip_horizontal())).interaction(
					if node.ty == NodeType::Master {
						Interaction::NoDrop
					} else {
						Interaction::Grab
					}
				),
				opaque(
					mouse_area(ContextMenu::new(
						column![
							text_input(placeholder, &*node.name)
								.on_input(|name| Message::ChannelNameChanged(node.id, name.into()))
								.padding(0)
								.size(13)
								.align_x(Center)
								.style(text_input_transparent),
							node.pan_knob(25.0, enabled),
							row![
								text_icon_button("M", button_style(soloed)).on_press(
									if node.ty == NodeType::Track {
										Message::TrackToggleEnabled(node.id)
									} else {
										Message::ChannelToggleEnabled(node.id)
									}
								),
								text_icon_button("S", button_style(soloed)).on_press_maybe(
									(node.ty == NodeType::Track)
										.then_some(Message::TrackToggleSolo(node.id)),
								),
								select_area::Blocker::new(
									icon_button(
										x(),
										if enabled {
											button::danger
										} else {
											button::secondary
										},
									)
									.on_press_maybe(match node
										.ty
									{
										NodeType::Master => None,
										NodeType::Channel => Some(Message::ChannelRemove(node.id)),
										NodeType::Track => Some(Message::TrackRemove(node.id)),
									})
								),
							]
							.spacing(5),
							row![
								icon_button(
									if node.bypassed { power_off() } else { power() },
									button_style(node.bypassed)
								)
								.on_press(Message::ChannelToggleBypassed(node.id)),
								icon_button(
									arrow_up_down(),
									button_style(node.utility.volume.is_sign_negative())
								)
								.on_press(
									Message::ChannelVolumeChanged(node.id, -node.utility.volume)
								),
								match node.utility.pan {
									PanMode::Stereo(..) => icon_button(
										chevrons_left_right_ellipsis(),
										button_style(false),
									)
									.on_press(Message::ChannelPanChanged(
										node.id,
										PanMode::SplitStereo(-1.0, 1.0),
									)),
									PanMode::SplitStereo(..) => {
										icon_button(circle_ellipsis(), button_style(false))
											.on_press(Message::ChannelPanChanged(
												node.id,
												PanMode::Stereo(0.0),
											))
									}
								}
							]
							.spacing(5),
							center_x(
								text(format_db(node.utility.volume.abs()))
									.size(13)
									.line_height(1.0)
							)
							.style(weak_bordered_box)
							.padding(2),
							row![
								column![
									space().height(3),
									row![
										PeakMeter::new(&node.peaks[0]).width(16.0).enabled(enabled),
										PeakMeter::new(&node.peaks[1]).width(16.0).enabled(enabled),
									]
									.spacing(3),
									container(space().width(35).height(3)).style(
										container_with_radius(
											if node.ty != NodeType::Track {
												container::transparent
											} else if node.polyphony > 0 {
												container::primary
											} else {
												container::secondary
											},
											border::bottom(f32::INFINITY),
										),
									)
								]
								.spacing(5),
								ContextMenu::new(
									vertical_slider(
										0.0..=MAX_VOL,
										node.utility.volume.abs().cbrt(),
										|v| Message::ChannelVolumeChanged(
											node.id,
											v.powi(3).copysign(node.utility.volume),
										)
									)
									.default(1f32)
									.width(17)
									.step(f32::EPSILON)
									.handle((15, 20))
									.style(slider_with_radius(
										if enabled {
											slider::primary
										} else {
											slider::secondary
										},
										5
									)),
									|| node.volume_context_menu(Tab::Mixer)
								),
							]
							.spacing(3),
							{
								let incoming =
									self.arrangement.node(node.id).outgoing.get(&self.selected);
								let outgoing =
									self.arrangement.node(self.selected).outgoing.get(&node.id);

								let down = |r: border::Radius| {
									select_area::Blocker::new(
										button(chevron_down())
											.padding(0)
											.style(button_with_radius(
												if enabled && incoming.is_some() {
													button::primary
												} else {
													button::secondary
												},
												r,
											))
											.on_press_maybe(if outgoing.is_some() {
												None
											} else if incoming.is_some() {
												Some(Message::Disconnect(node.id, self.selected))
											} else {
												Some(Message::Connect(node.id, self.selected))
											}),
									)
								};

								let up = |r: border::Radius| {
									select_area::Blocker::new(
										button(chevron_up())
											.padding(0)
											.style(button_with_radius(
												if enabled && outgoing.is_some() {
													button::primary
												} else {
													button::secondary
												},
												r,
											))
											.on_press_maybe(if incoming.is_some() {
												None
											} else if outgoing.is_some() {
												Some(Message::Disconnect(self.selected, node.id))
											} else {
												Some(Message::Connect(self.selected, node.id))
											}),
									)
								};

								column![
									track.map_or_else(
										|| space::vertical().height(36).into(),
										|track| track
											.inputs_toolbar(enabled, self.arrangement.transport())
									),
									incoming
										.map(|val| (val, node.id, self.selected))
										.or_else(|| outgoing.map(|val| (
											val,
											self.selected,
											node.id
										)))
										.map_or_else(
											|| Element::new(space::vertical().height(14)),
											|(val, from, to)| {
												select_area::Blocker::new(ContextMenu::new(
													slider(0.0..=1.0, val.cbrt(), move |val| {
														Message::SetMix(from, to, val.powi(3))
													})
													.default(1f32)
													.step(f32::EPSILON)
													.handle((4, 4))
													.height(14)
													.style(if enabled {
														slider::primary
													} else {
														slider::secondary
													}),
													move || {
														container(
															menu_entry(
																rotate_ccw(),
																"Reset",
																"Ctrl-Click",
															)
															.on_press(Message::SetMix(
																from, to, 1.0,
															)),
														)
														.width(160)
														.style(container_with_radius(
															weaker_bordered_box,
															5,
														))
														.into()
													},
												))
												.into()
											}
										),
									if node.id == self.selected {
										row![
											ContextMenu::new(
												button(volume_2().size(TEXT_HEIGHT))
													.padding((LINE_HEIGHT - TEXT_HEIGHT) / 2.0)
													.style(button_with_radius(
														if !node.output.enable_audio {
															button::secondary
														} else if !node.output.fits_in(
															self.arrangement
																.transport()
																.output_channels
																.get(),
														) {
															button::warning
														} else if enabled {
															button::primary
														} else {
															button::secondary
														},
														border::left(5),
													))
													.on_press(Message::OutputChangeChannels(
														node.id,
														node.output.enable_audio(
															!node.output.enable_audio
														),
													)),
												|| node.audio_output_context_menu(
													self.arrangement.transport()
												)
											),
											ContextMenu::new(
												button(midi_port().size(TEXT_HEIGHT))
													.padding((LINE_HEIGHT - TEXT_HEIGHT) / 2.0)
													.style(button_with_radius(
														if !node.output.enable_midi {
															button::secondary
														} else if enabled {
															button::primary
														} else {
															button::secondary
														},
														border::right(5),
													))
													.on_press(Message::OutputChangeChannels(
														node.id,
														node.output
															.enable_midi(!node.output.enable_midi),
													)),
												|| node.midi_output_context_menu()
											)
										]
									} else {
										match (node.ty, self.arrangement.node(self.selected).ty) {
											(NodeType::Track, NodeType::Track) => {
												row![].height(LINE_HEIGHT)
											}
											(_, NodeType::Master)
											| (NodeType::Track, NodeType::Channel) => row![down(border::radius(5))],
											(NodeType::Master, _) | (_, NodeType::Track) => {
												row![up(border::radius(5))]
											}
											_ => row![down(border::left(5)), up(border::right(5))],
										}
									}
								]
								.align_x(Center)
							},
						]
						.align_x(Center)
						.padding(5)
						.spacing(5),
						|| node.main_context_menu(Tab::Mixer)
					))
					.interaction(Interaction::Pointer)
				)
			])
			.width(65)
			.id(node.widget_id.clone())
			.style(container_with_radius(
				selectable_box(weakest_bordered_box, node.id == self.selected),
				border::top(5),
			)),
		)
		.on_select_maybe((node.id != self.selected).then_some(Message::ChannelSelect(node.id)))
		.into()
	}

	fn view_piano_roll<'a>(&'a self, state: &'a State) -> Element<'a, Message> {
		let Some(clip) = self.midi_clip() else {
			return center("No MIDI clip selected.").into();
		};

		Seeker::new(
			self.arrangement.transport(),
			self.arrangement.stop_pos(),
			&state.grid,
			self.piano_roll.borrow().position
				+ Vector::new(
					(((clip.position.start() * clip.stretch.abs())
						.to_frames(self.arrangement.transport()) as f64
						- clip
							.position
							.offset()
							.to_frames(self.arrangement.transport())
							as f64)
						/ f64::from(frames_per_px(
							self.piano_roll.borrow().scale,
							self.arrangement.transport(),
						))) as f32,
					0.0,
				),
			self.piano_roll.borrow().scale - Vector::new(f64::log2(clip.stretch) as f32, 0.0),
			Piano::new(self.piano_roll.borrow().scale),
			PianoRoll::new(
				&self.piano_roll,
				self.arrangement.transport(),
				&state.grid,
				self.arrangement.midi_patterns()[&clip.pattern]
					.notes
					.iter()
					.enumerate()
					.map(|(index, note)| {
						Note::new(
							index,
							note,
							&self.piano_roll,
							self.arrangement.transport(),
							&state.grid,
							Message::PianoRollAction,
						)
					}),
				Message::PianoRollAction,
			),
			Message::SeekTo,
			Message::SetLoopMarker,
			|pos_diff, height, visible| {
				Message::PianoRollAction(piano_roll::Action::Pan(pos_diff, height, visible))
			},
			|scale_diff, cursor, height, visible| {
				Message::PianoRollAction(piano_roll::Action::Zoom(
					scale_diff, cursor, height, visible,
				))
			},
		)
		.into()
	}

	pub fn subscription(&self) -> Subscription<Message> {
		Subscription::batch([
			every(Duration::from_secs(1)).map(|_| Message::RequestUpdate),
			if self.arrangement.queue_empty() {
				Subscription::none()
			} else {
				frames().map(|_| Message::DrainQueue)
			},
		])
	}

	pub fn keybinds(
		key: &keyboard::Key,
		physical_key: keyboard::key::Physical,
		modifiers: keyboard::Modifiers,
		repeat: bool,
	) -> Option<fn(Tab) -> Message> {
		match (
			modifiers.command(),
			modifiers.shift(),
			modifiers.alt(),
			repeat,
		) {
			(false, false, false, repeat) => match key.as_ref() {
				keyboard::Key::Named(
					keyboard::key::Named::Delete | keyboard::key::Named::Backspace,
				) if !repeat => Some(Message::Delete),
				keyboard::Key::Named(keyboard::key::Named::Escape) if !repeat => {
					Some(Message::Escape)
				}
				keyboard::Key::Named(keyboard::key::Named::ArrowUp) => Some(Message::ArrowUp),
				keyboard::Key::Named(keyboard::key::Named::ArrowDown) => Some(Message::ArrowDown),
				keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => Some(Message::ArrowLeft),
				keyboard::Key::Named(keyboard::key::Named::ArrowRight) => Some(Message::ArrowRight),
				_ => None,
			},
			(true, false, false, repeat) => match key.to_latin(physical_key) {
				Some('a') if !repeat => Some(Message::SelectAll),
				Some('d') => Some(Message::Duplicate),
				_ => match key.as_ref() {
					keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
						Some(Message::TransposeOctUp)
					}
					keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
						Some(Message::TransposeOctDown)
					}
					_ => None,
				},
			},
			(true, true, false, false) => match key.to_latin(physical_key) {
				Some('a') => Some(Message::SelectInverse),
				_ => None,
			},
			(false, false, true, false) => match key.to_latin(physical_key) {
				Some('i') => Some(Message::Invert),
				Some('j') => Some(Message::Join),
				Some('m') => Some(Message::ToggleEnabled),
				Some('n') => Some(Message::Normalize),
				Some('q') => Some(Message::Quantize),
				Some('r') => Some(Message::Reverse),
				Some('s') => Some(Message::ToggleSolo),
				_ => None,
			},
			_ => None,
		}
	}

	pub fn autoscroll(
		&mut self,
		before: SecondsTime,
		after: SecondsTime,
		config: &Config,
		state: &mut State,
	) {
		if state.autoscroll && after != before {
			let pos_diff = Vector::new(
				(after.to_frames(self.arrangement.transport()) as f32
					- before.to_frames(self.arrangement.transport()) as f32)
					/ frames_per_px(self.playlist.get_mut().scale, self.arrangement.transport()),
				0.0,
			);

			_ = self.handle_playlist_action(
				playlist::Action::Pan(pos_diff, f32::INFINITY),
				config,
				state,
			);
		}
	}

	pub fn save(&self, clap_host: &mut ClapHost) -> Vec<u8> {
		let playlist = self.playlist.borrow();
		let piano_roll = self.piano_roll.borrow();

		let view = proto::ViewState {
			playlist: proto::TabState {
				position: proto::Vector {
					x: playlist.position.x,
					y: playlist.position.y,
				},
				scale: proto::Vector {
					x: playlist.scale.x,
					y: playlist.scale.y,
				},
			},
			piano_roll: proto::TabState {
				position: proto::Vector {
					x: piano_roll.position.x,
					y: piano_roll.position.y,
				},
				scale: proto::Vector {
					x: piano_roll.scale.x,
					y: piano_roll.scale.y,
				},
			},
		};

		self.arrangement.save(clap_host, view)
	}

	pub fn rebuild_stream(&mut self) -> Task<Message> {
		let (_, a_receiver) = oneshot::channel();
		Task::perform(
			self.arrangement
				.request_processor_and_pool(PullSlot::Empty(a_receiver))
				.into_future(),
			Result::ok,
		)
		.and_then(Task::done)
		.map(Box::new)
		.map(NoDebug)
		.map(NoClone)
		.map(Message::RebuildStream)
	}

	pub fn hover_file(&mut self, file: Arc<Path>, kind: FileKind) {
		self.playlist.get_mut().status = playlist::Status::Hovering(file, kind, None);
	}

	pub fn preview_file(
		&mut self,
		path: Arc<Path>,
		config: &Config,
		state: &mut State,
	) -> Action<daw::Instruction, Message> {
		if let Some(sample) = self
			.arrangement
			.samples()
			.values()
			.find(|sample| sample.path == path)
		{
			self.update(Message::AudioPreview(sample.id), config, state)
		} else {
			self.loading += 1;
			Task::future(unblock(|| Sample::new(path)))
				.then(move |sample| {
					if let Some(sample) = sample {
						let id = sample.id;
						Task::done(Message::SampleLoaded(Some(Box::new(sample))))
							.chain(Task::done(Message::AudioPreview(id)))
					} else {
						Task::done(Message::SampleLoaded(None))
					}
				})
				.into()
		}
	}

	pub fn finish(&mut self, tab: Tab) {
		match tab {
			Tab::Playlist => self.playlist.get_mut().finish(),
			Tab::Mixer => {}
			Tab::PianoRoll => self.piano_roll.get_mut().finish(),
		}
	}

	pub fn clear(&mut self, tab: Tab) {
		match tab {
			Tab::Playlist => self.playlist.get_mut().clear(),
			Tab::Mixer => {}
			Tab::PianoRoll => self.piano_roll.get_mut().clear(),
		}
	}

	pub fn loading(&self) -> bool {
		self.loading > 0
	}

	fn midi_clip(&self) -> Option<MidiClip> {
		let (track, clip) = self.midi_clip?;
		if let generic_daw_core::Clip::Midi(clip) = self.arrangement.tracks()[track].clips[clip] {
			Some(clip)
		} else {
			None
		}
	}

	fn select_prev(&mut self) {
		self.selected = match self.arrangement.node(self.selected).ty {
			NodeType::Master => self.selected,
			NodeType::Track => self
				.arrangement
				.tracks()
				.iter()
				.rev()
				.skip_while(|track| track.id != self.selected)
				.nth(1)
				.map_or_else(|| self.arrangement.master().id, |track| track.id),
			NodeType::Channel => self
				.arrangement
				.channels()
				.iter()
				.rev()
				.skip_while(|channel| channel.id != self.selected)
				.nth(1)
				.map(|channel| channel.id)
				.or_else(|| self.arrangement.tracks().last().map(|track| track.id))
				.unwrap_or_else(|| self.arrangement.master().id),
		};
	}

	fn select_next(&mut self) {
		self.selected = match self.arrangement.node(self.selected).ty {
			NodeType::Master => self
				.arrangement
				.tracks()
				.first()
				.map(|track| track.id)
				.or_else(|| {
					self.arrangement
						.channels()
						.first()
						.map(|channel| channel.id)
				})
				.unwrap_or(self.selected),
			NodeType::Track => self
				.arrangement
				.tracks()
				.iter()
				.skip_while(|track| track.id != self.selected)
				.nth(1)
				.map(|track| track.id)
				.or_else(|| {
					self.arrangement
						.channels()
						.first()
						.map(|channel| channel.id)
				})
				.unwrap_or(self.selected),
			NodeType::Channel => self
				.arrangement
				.channels()
				.iter()
				.skip_while(|&channel| channel.id != self.selected)
				.nth(1)
				.map_or(self.selected, |channel| channel.id),
		};
	}

	fn update_selection<T: Into<Option<(usize, usize)>>>(
		&mut self,
		mut f: impl FnMut((usize, usize)) -> T,
	) {
		self.midi_clip = self.midi_clip.and_then(|midi_clip| f(midi_clip).into());

		let playlist = self.playlist.get_mut();
		playlist.primary = playlist
			.primary
			.drain()
			.filter_map(|primary| f(primary).into())
			.collect();
		playlist.secondary = playlist
			.secondary
			.drain()
			.filter_map(|secondary| f(secondary).into())
			.collect();
	}
}

fn update_selection_insert_track((ct, cc): (usize, usize), track: usize) -> (usize, usize) {
	(if ct < track { ct } else { ct + 1 }, cc)
}

fn update_selection_delete_track((ct, cc): (usize, usize), track: usize) -> Option<(usize, usize)> {
	match ct.cmp(&track) {
		Ordering::Less => Some((ct, cc)),
		Ordering::Equal => None,
		Ordering::Greater => Some((ct - 1, cc)),
	}
}

fn update_selection_move_track(
	(ct, cc): (usize, usize),
	track: usize,
	new_track: usize,
) -> (usize, usize) {
	match (ct.cmp(&track), ct.cmp(&new_track)) {
		(Ordering::Less, Ordering::Less) | (Ordering::Greater, Ordering::Greater) => (ct, cc),
		(Ordering::Equal, _) => (new_track, cc),
		(Ordering::Less, Ordering::Equal | Ordering::Greater) => (ct + 1, cc),
		(Ordering::Greater, Ordering::Less | Ordering::Equal) => (ct - 1, cc),
	}
}

fn update_selection_delete_clip(
	(ct, cc): (usize, usize),
	track: usize,
	clip: usize,
) -> Option<(usize, usize)> {
	if ct == track {
		match cc.cmp(&clip) {
			Ordering::Less => Some((ct, cc)),
			Ordering::Equal => None,
			Ordering::Greater => Some((ct, cc - 1)),
		}
	} else {
		Some((ct, cc))
	}
}

fn update_selection_move_clip(
	(ct, cc): (usize, usize),
	track: usize,
	clip: usize,
	new_track: usize,
	new_clip: usize,
) -> (usize, usize) {
	match (
		ct.cmp(&track),
		cc.cmp(&clip),
		ct.cmp(&new_track),
		cc.cmp(&new_clip),
	) {
		(Ordering::Less | Ordering::Greater, _, Ordering::Less | Ordering::Greater, _) => (ct, cc),
		(Ordering::Equal, Ordering::Equal, _, _) => (new_track, new_clip),
		(_, Ordering::Greater, Ordering::Less | Ordering::Greater, _)
		| (Ordering::Equal, Ordering::Greater, Ordering::Equal, Ordering::Less) => (ct, cc - 1),
		(Ordering::Less | Ordering::Greater, _, _, Ordering::Equal | Ordering::Greater)
		| (Ordering::Equal, Ordering::Less, Ordering::Equal, Ordering::Equal | Ordering::Greater) => {
			(ct, cc + 1)
		}
		_ => (ct, cc),
	}
}

pub fn amp_to_db(amp: f32) -> f32 {
	20.0 * amp.log10()
}

pub fn db_to_amp(db: f32) -> f32 {
	10f32.powf(db / 20.0)
}

pub fn format_db(amp: f32) -> String {
	let db = amp_to_db(amp.abs());
	let dba = db.abs();

	format!(
		"{}{dba:.*} dB{}",
		if dba < 0.05 {
			""
		} else if db.is_sign_positive() {
			"+"
		} else {
			"-"
		},
		(dba < 99.95).into(),
		if amp.is_sign_positive() { "" } else { " (i)" }
	)
}

pub fn format_pan(pan: f32) -> String {
	let pan = (pan * 100.0).round() as i8;
	match pan.cmp(&0) {
		Ordering::Greater => format!("{}% right", pan.abs()),
		Ordering::Equal => "center".to_owned(),
		Ordering::Less => format!("{}% left", pan.abs()),
	}
}

pub fn format_mix(amt: f32) -> String {
	format!(
		"{:.0}%{}",
		amt.abs() * 100.0,
		if amt.is_sign_positive() { "" } else { " (i)" }
	)
}
