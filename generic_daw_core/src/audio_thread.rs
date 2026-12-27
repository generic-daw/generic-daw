use crate::{
	Channel, Channels, Clip, ClipId, Event, MidiKey, MidiNote, MidiNoteId, MidiPattern,
	MidiPatternId, Node, NodeId, PanMode, Plugin, Point, PullSlot, PushSlot, Sample, SampleId,
	ThreadPool,
	time::{BeatRange, BeatTime, SecondsTime},
};
use audio_graph::{
	self, AudioGraph,
	thread_pool::{Injector, WorkList},
};
use clap_host::{
	ClapId, RenderMode, ThreadPoolExecutor,
	events::{EventFlags, EventHeader, TransportEvent, TransportFlags},
};
use dsp::resample_cubic;
use log::{trace, warn};
use midir::MidiOutputConnection;
use midly::num::{u4, u7};
use rtrb::{Consumer, Producer, PushError};
use std::{
	any::Any,
	collections::HashMap,
	mem::MaybeUninit,
	num::NonZero,
	time::{Duration, Instant},
};
use utils::{NoDebug, boxed_slice, include_f32s, unique_id};

unique_id!(Version);

static ON_BAR_CLICK: [f32; 2940] = include_f32s!("../../assets/on_bar_click.pcm");
static OFF_BAR_CLICK: [f32; 2940] = include_f32s!("../../assets/off_bar_click.pcm");

#[derive(Debug)]
pub enum Message {
	NodeAction(NodeId, NodeAction),
	MidiPatternAction(MidiPatternId, MidiPatternAction),

	SampleAdd(Sample),
	SampleRemove(SampleId, Box<MaybeUninit<Sample>>),
	MidiPatternAdd(MidiPattern),
	MidiPatternRemove(MidiPatternId, Box<MaybeUninit<MidiPattern>>),

	NodeAdd(Box<Node>),
	NodeRemove(NodeId, Box<MaybeUninit<Node>>),
	NodeConnect(NodeId, NodeId),
	NodeSetMix(NodeId, NodeId, f32),
	NodeDisconnect(NodeId, NodeId),
	NodeToggleKind(NodeId),

	AudioPreview(Option<AudioPreview>),
	Bpm(NonZero<u16>),
	Numerator(NonZero<u8>),
	Swing(f64),
	TogglePlayback,
	ToggleMetronome,
	Position(Version, SecondsTime),
	LoopRange(Option<BeatRange>),
	Reset,

	RequestUpdate,
	ReturnUpdate(Vec<Update>),

	RequestProcessor(oneshot::Sender<AudioThread>, Box<PullSlot<AudioThread>>),
	RequestProcessorAndPool(
		oneshot::Sender<(AudioThread, ThreadPool)>,
		Box<PullSlot<(PullSlot<AudioThread>, ThreadPool)>>,
	),
}

const _: () = assert!(size_of::<Message>() == 64);

#[derive(Clone, Copy, Debug)]
pub struct TimedMidiAction<T> {
	pub ts: T,
	pub action: MidiAction,
}

#[derive(Clone, Copy, Debug)]
pub enum MidiAction {
	NoteOn(u4, u7, u7),
	NoteOff(u4, u7, u7),
}

impl MidiAction {
	#[must_use]
	pub const fn channel(self) -> u4 {
		match self {
			Self::NoteOn(channel, _, _) | Self::NoteOff(channel, _, _) => channel,
		}
	}

	#[must_use]
	pub const fn key(self) -> u7 {
		match self {
			Self::NoteOn(_, key, _) | Self::NoteOff(_, key, _) => key,
		}
	}

	#[must_use]
	pub const fn velocity(self) -> u7 {
		match self {
			Self::NoteOn(_, _, velocity) | Self::NoteOff(_, _, velocity) => velocity,
		}
	}
}

#[derive(Debug)]
pub enum NodeAction {
	ClipAdd(Box<Clip>),
	ClipRemove(ClipId),
	ClipMoveTo(ClipId, BeatTime),
	ClipTrimStartTo(ClipId, BeatTime),
	ClipTrimEndTo(ClipId, BeatTime),
	ClipVolumeChanged(ClipId, f32),
	ClipFadeStartLen(ClipId, SecondsTime),
	ClipFadeStartP(ClipId, Point),
	ClipFadeStartToggleSymmetric(ClipId),
	ClipFadeEndLen(ClipId, SecondsTime),
	ClipFadeEndP(ClipId, Point),
	ClipFadeEndToggleSymmetric(ClipId),
	ClipStretchStartTo(ClipId, BeatTime),
	ClipStretchEndTo(ClipId, BeatTime),
	ClipReverse(ClipId),
	ClipSlipTo(ClipId, BeatTime),

	InputSetChannels(Channels),
	InputSetAudioRecording(Option<Producer<[f32; 2]>>),
	InputSetMidiRecording(Option<Producer<TimedMidiAction<BeatTime>>>),

	OutputSetChannels(Channels),

	ChannelToggleEnabled,
	ChannelToggleBypassed,
	ChannelVolumeChanged(f32),
	ChannelPanChanged(PanMode),

	PluginInsert(usize, Box<PushSlot<Option<Plugin>>>),
	PluginRemove(usize),
	PluginActivate(usize, Box<Plugin>),
	PluginDeactivate(usize),
	PluginMoveTo(usize, usize),
	PluginMixChanged(usize, f32),
	PluginParamChanged(usize, ClapId, f32),
}

#[derive(Clone, Copy, Debug)]
pub enum MidiPatternAction {
	Add(MidiNote),
	Remove(MidiNoteId),
	ChangeKey(MidiNoteId, MidiKey),
	ChangeVelocity(MidiNoteId, f32),
	MoveTo(MidiNoteId, BeatTime),
	TrimStartTo(MidiNoteId, BeatTime),
	TrimEndTo(MidiNoteId, BeatTime),
}

#[derive(Debug)]
pub enum Update {
	Recorded(usize),
	RecordingInterrupted(SecondsTime),
	AudioRecordingInterrupted(NodeId),
	MidiRecordingInterrupted(NodeId),
	AudioPreviewEnded(Version),
	Peaks(NodeId, [f32; 2]),
	Polyphony(NodeId, usize),
	ConnectFailed(NodeId, NodeId),
	Dealloc(Box<dyn Any + Send>),
}

#[derive(Debug)]
pub struct Batch {
	pub version: Version,
	pub position: SecondsTime,
	pub updates: Vec<Update>,
	pub load_duration: Duration,
	pub load_frames: usize,
	pub now: Instant,
}

#[derive(Clone, Copy, Debug)]
pub struct LoopSplit {
	pub offset: usize,
	pub frames: usize,
	pub going_to_wrap_to: Option<SecondsTime>,
}

#[derive(Clone, Copy, Debug)]
pub struct Transport {
	pub version: Version,
	pub input_channels: u16,
	pub output_channels: NonZero<u16>,
	pub sample_rate: NonZero<u32>,
	pub frames: NonZero<u32>,
	pub bpm: NonZero<u16>,
	pub numerator: NonZero<u8>,
	pub swing: f64,
	pub playing: bool,
	pub metronome: bool,
	pub position: SecondsTime,
	pub loop_range: Option<BeatRange>,
}

impl Transport {
	#[must_use]
	pub fn new(
		input_channels: u16,
		output_channels: NonZero<u16>,
		sample_rate: NonZero<u32>,
		frames: NonZero<u32>,
	) -> Self {
		Self {
			version: Version::unique(),
			input_channels,
			output_channels,
			sample_rate,
			frames,
			bpm: NonZero::new(140).unwrap(),
			numerator: NonZero::new(4).unwrap(),
			swing: 0.5,
			playing: false,
			metronome: false,
			position: SecondsTime::ZERO,
			loop_range: None,
		}
	}

	#[must_use]
	pub fn as_clap(&self) -> TransportEvent {
		TransportEvent {
			header: EventHeader::new_core(0, EventFlags::empty()),
			flags: TransportFlags::HAS_TEMPO
				| TransportFlags::HAS_BEATS_TIMELINE
				| TransportFlags::HAS_SECONDS_TIMELINE
				| TransportFlags::HAS_TIME_SIGNATURE
				| if self.playing {
					TransportFlags::IS_PLAYING
				} else {
					TransportFlags::empty()
				}
				| if self.loop_range.is_some() {
					TransportFlags::IS_LOOP_ACTIVE
				} else {
					TransportFlags::empty()
				},
			song_pos_beats: self.position.to_beat_time(self).to_clap(),
			song_pos_seconds: self.position.to_clap(),
			tempo: self.bpm.get().into(),
			tempo_inc: 0.0,
			loop_start_beats: self
				.loop_range
				.map_or_default(|loop_range| loop_range.start().to_clap()),
			loop_end_beats: self
				.loop_range
				.map_or_default(|loop_range| loop_range.end().to_clap()),
			loop_start_seconds: self
				.loop_range
				.map_or_default(|loop_range| loop_range.start().to_seconds_time(self).to_clap()),
			loop_end_seconds: self
				.loop_range
				.map_or_default(|loop_range| loop_range.end().to_seconds_time(self).to_clap()),
			bar_start: self.position.to_beat_time(self).bar_floor(self).to_clap(),
			bar_number: self.position.to_beat_time(self).bar(self) as i32,
			time_signature_numerator: self.numerator.get().into(),
			time_signature_denominator: 4,
		}
	}

	#[expect(clippy::return_self_not_must_use)]
	pub fn split_loop(mut self, frames: usize, mut f: impl FnMut(&LoopSplit, &Self)) -> Self {
		let mut split = LoopSplit {
			offset: 0,
			frames,
			going_to_wrap_to: None,
		};

		while frames > split.offset {
			(split.frames, split.going_to_wrap_to) = if self.playing
				&& let Some(loop_range) = self.loop_range
				&& let end = loop_range.end().to_seconds_time(&self)
				&& let Some(len) = end.checked_sub(self.position)
				&& let len = len.to_frames(&self)
				&& len <= frames - split.offset
			{
				(len, Some(loop_range.start().to_seconds_time(&self)))
			} else {
				(frames - split.offset, None)
			};

			f(&split, &self);

			if let Some(position) = split.going_to_wrap_to {
				self.position = position;
			} else {
				self.position += SecondsTime::from_frames(split.frames, &self);
			}

			split.offset += split.frames;
		}

		self
	}
}

#[derive(Debug)]
pub struct State {
	pub transport: Transport,
	pub samples: HashMap<SampleId, Sample>,
	pub midi_patterns: HashMap<MidiPatternId, MidiPattern>,
	pub render_mode: RenderMode,
	pub audio_input: Box<[f32]>,
	pub midi_input: Vec<TimedMidiAction<u64>>,
	pub playing: HashMap<(u4, u7), u7>,
}

impl State {
	fn reset(&mut self) {
		self.midi_input
			.extend(
				self.playing
					.drain()
					.map(|((channel, key), velocity)| TimedMidiAction {
						ts: 0,
						action: MidiAction::NoteOff(channel, key, velocity),
					}),
			);
	}
}

#[derive(Debug)]
pub struct Scratch {
	pub audio: Box<[[f32; 2]]>,
	pub events: Vec<Event>,
}

#[derive(Debug)]
pub struct Inject<'a>(pub ThreadPoolExecutor<'a>);

impl WorkList for Inject<'_> {
	type Item = u32;
	type Scratch = ();
	type Inject = !;

	fn next_item(&self) -> Option<Self::Item> {
		self.0.next_task()
	}

	fn do_work(
		&self,
		item: Self::Item,
		_scratch: &mut Self::Scratch,
		_injector: &Injector<Self::Inject>,
	) -> Option<Self::Item> {
		self.0.exec_task(item);
		None
	}
}

#[derive(Clone, Copy, Debug)]
pub struct AudioPreview {
	version: Version,
	sample: SampleId,
	cursor: SecondsTime,
}

impl AudioPreview {
	#[must_use]
	pub fn new(sample: SampleId) -> Self {
		Self {
			version: Version::unique(),
			sample,
			cursor: SecondsTime::ZERO,
		}
	}

	#[must_use]
	pub fn version(&self) -> Version {
		self.version
	}
}

#[derive(Debug)]
pub struct AudioThread {
	audio_graph: AudioGraph<Node>,
	master: NodeId,
	audio_preview: Option<AudioPreview>,
	load_duration: Duration,
	load_frames: usize,
	producer: Producer<Batch>,
	consumer: Consumer<Message>,
	needs_update: bool,
	update_buffers: Vec<Vec<Update>>,
	updates: Vec<Update>,
}

impl AudioThread {
	#[must_use]
	pub fn create(
		input_channels: u16,
		output_channels: NonZero<u16>,
		sample_rate: NonZero<u32>,
		frames: NonZero<u32>,
		producer: Producer<Batch>,
		consumer: Consumer<Message>,
	) -> (Self, NodeId, Transport) {
		let transport = Transport::new(input_channels, output_channels, sample_rate, frames);

		let master_channel = Channel::new(Channels::base(output_channels.get()).enable_audio(true));
		let master = master_channel.id();

		let mut audio_graph = AudioGraph::new(
			State {
				transport,
				samples: HashMap::new(),
				midi_patterns: HashMap::new(),
				render_mode: RenderMode::Realtime,
				audio_input: boxed_slice![0.0; usize::from(input_channels) * frames.get() as usize],
				midi_input: Vec::with_capacity(
					((31250 + 313) * frames.get() as usize).div_ceil(sample_rate.get() as usize),
				),
				playing: HashMap::with_capacity(16 * 128),
			},
			transport.frames,
		);

		audio_graph.insert(master_channel.into());

		let processor = Self {
			audio_graph,
			master,
			audio_preview: None,
			load_duration: Duration::ZERO,
			load_frames: 0,
			producer,
			consumer,
			needs_update: false,
			update_buffers: Vec::new(),
			updates: Vec::new(),
		};

		(processor, master, transport)
	}

	pub fn create_pool(&self) -> ThreadPool {
		NoDebug(audio_graph::ThreadPool::new_with_scratch(|| Scratch {
			audio: boxed_slice![[0.0; 2]; self.transport().frames.get() as usize],
			events: Vec::new(),
		}))
	}

	pub fn change_config(
		&mut self,
		input_channels: u16,
		output_channels: NonZero<u16>,
		sample_rate: NonZero<u32>,
		frames: NonZero<u32>,
	) {
		if self.transport().frames != frames {
			self.audio_graph.change_max_frames(frames);
		}

		if self.transport().input_channels != input_channels || self.transport().frames != frames {
			self.state_mut().audio_input =
				boxed_slice![0.0; usize::from(input_channels) * frames.get() as usize];
		}

		if self.transport().sample_rate != sample_rate || self.transport().frames != frames {
			self.audio_graph
				.for_each_node_mut(|node, _, _, _| node.restart_all_plugins());
			self.state_mut().midi_input = Vec::with_capacity(
				((31250 + 313) * frames.get() as usize).div_ceil(sample_rate.get() as usize),
			);
		}

		self.transport_mut().input_channels = input_channels;
		self.transport_mut().output_channels = output_channels;
		self.transport_mut().sample_rate = sample_rate;
		self.transport_mut().frames = frames;

		self.updates
			.push(Update::RecordingInterrupted(self.transport().position));
	}

	#[must_use]
	fn recv_events(&mut self) -> Option<Action> {
		while let Ok(msg) = self.consumer.pop() {
			trace!("{msg:?}");

			match msg {
				Message::NodeAction(node, action) => {
					self.audio_graph.for_node_mut(node, |node, state, _, _| {
						node.apply(action, state, &mut self.updates);
					});
				}
				Message::MidiPatternAction(pattern, action) => {
					self.state_mut()
						.midi_patterns
						.get_mut(&pattern)
						.unwrap()
						.apply(action);
				}
				Message::SampleAdd(sample) => {
					let sample = self.state_mut().samples.insert(sample.id, sample);
					debug_assert!(sample.is_none());
				}
				Message::SampleRemove(sample, uninit) => {
					let sample = self.state_mut().samples.remove(&sample);
					debug_assert!(sample.is_some());
					if let Some(sample) = sample {
						self.updates
							.push(Update::Dealloc(Box::write(uninit, sample) as _));
					}
				}
				Message::MidiPatternAdd(pattern) => {
					let pattern = self.state_mut().midi_patterns.insert(pattern.id, pattern);
					debug_assert!(pattern.is_none());
				}
				Message::MidiPatternRemove(pattern, uninit) => {
					let pattern = self.state_mut().midi_patterns.remove(&pattern);
					debug_assert!(pattern.is_some());
					if let Some(pattern) = pattern {
						self.updates
							.push(Update::Dealloc(Box::write(uninit, pattern) as _));
					}
				}
				Message::NodeAdd(node) => {
					let (node, uninit) = Box::take(node);
					self.updates.push(Update::Dealloc(uninit));
					let node = self.audio_graph.insert(node);
					debug_assert!(node.is_none());
				}
				Message::NodeRemove(node, uninit) => {
					let node = self.audio_graph.remove(node);
					debug_assert!(node.is_some());
					if let Some(node) = node {
						self.updates
							.push(Update::Dealloc(Box::write(uninit, node) as _));
					}
				}
				Message::NodeConnect(from, to) => {
					if !self.audio_graph.connect(from, to) {
						self.updates.push(Update::ConnectFailed(from, to));
					}
				}
				Message::NodeSetMix(from, to, mix) => self.audio_graph.set_mix(from, to, mix),
				Message::NodeDisconnect(from, to) => self.audio_graph.disconnect(from, to),
				Message::NodeToggleKind(node) => self
					.audio_graph
					.for_node_mut(node, |node, state, _, _| node.toggle_kind(&state.transport)),
				Message::AudioPreview(audio_preview) => self.audio_preview = audio_preview,
				Message::Bpm(bpm) => self.transport_mut().bpm = bpm,
				Message::Numerator(numerator) => self.transport_mut().numerator = numerator,
				Message::Swing(swing) => self.transport_mut().swing = swing,
				Message::TogglePlayback => {
					self.transport_mut().playing.toggle();
					if self.transport().playing {
						self.audio_graph
							.for_each_node_mut(|node, state, _, _| node.start_playback(state));
					} else {
						let position = self.transport().position;
						self.updates.push(Update::RecordingInterrupted(position));
					}
				}
				Message::ToggleMetronome => self.transport_mut().metronome.toggle(),
				Message::Position(version, position) => {
					self.transport_mut().version = version;
					self.transport_mut().position = position;
					if self.transport().playing {
						self.updates.push(Update::RecordingInterrupted(position));
					}
				}
				Message::LoopRange(loop_range) => self.transport_mut().loop_range = loop_range,
				Message::Reset => {
					self.audio_graph.reset();
					self.state_mut().reset();
				}
				Message::RequestUpdate => self.needs_update = true,
				Message::ReturnUpdate(update) => {
					debug_assert!(update.is_empty());
					debug_assert!(update.capacity() != 0);
					self.update_buffers.push(update);
				}
				Message::RequestProcessor(sender, slot) => {
					let (slot, uninit) = Box::take(slot);
					self.updates.push(Update::Dealloc(uninit));
					return Some(Action::SendProcessor(sender, slot));
				}
				Message::RequestProcessorAndPool(sender, slot) => {
					let (slot, uninit) = Box::take(slot);
					self.updates.push(Update::Dealloc(uninit));
					return Some(Action::SendProcessorAndPool(sender, slot));
				}
			}
		}

		None
	}

	fn process(
		&mut self,
		pool: &mut ThreadPool,
		midi_input: &[TimedMidiAction<u64>],
		midi_output: Option<&mut MidiOutputConnection>,
		audio_input: &[f32],
		audio_output: &mut [f32],
	) -> Option<Action> {
		let start = Instant::now();
		let frames = audio_output.len() / usize::from(self.transport().output_channels.get());

		if self.updates.capacity() == 0 {
			self.updates = self.update_buffers.pop().unwrap_or_default();
		}

		if let Some(action) = self.recv_events() {
			return Some(action);
		}

		if self.updates.capacity() == 0 {
			self.updates = self.update_buffers.pop().unwrap_or_default();
		}

		self.read_in(midi_input, audio_input);

		self.audio_graph.process_all(pool, frames);
		self.metronome(frames);
		self.audio_preview(frames);

		self.write_out(midi_output, audio_output);

		self.audio_graph
			.for_each_node_mut(|node, _, _, _| node.collect_updates(&mut self.updates));

		let now = Instant::now();
		self.load_duration += now - start;
		self.load_frames += frames;

		if std::mem::take(&mut self.needs_update) || !self.updates.is_empty() {
			if self.updates.is_empty() && self.updates.capacity() != 0 {
				self.update_buffers.push(std::mem::take(&mut self.updates));
			}

			let batch = Batch {
				version: self.audio_graph.state().transport.version,
				position: self.audio_graph.state().transport.position,
				updates: std::mem::take(&mut self.updates),
				load_duration: std::mem::take(&mut self.load_duration),
				load_frames: std::mem::take(&mut self.load_frames),
				now,
			};

			if let Err(PushError::Full(Batch {
				updates,
				load_duration,
				load_frames,
				..
			})) = self.producer.push(batch)
			{
				warn!("full ring buffer");
				self.needs_update = true;
				self.updates = updates;
				self.load_duration = load_duration;
				self.load_frames = load_frames;
			}
		}

		None
	}

	fn metronome(&mut self, frames: usize) {
		if !self.transport().metronome || !self.transport().playing {
			return;
		}

		self.transport().split_loop(frames, |split, transport| {
			self.metronome_split(split, transport);
		});
	}

	fn metronome_split(&mut self, split: &LoopSplit, transport: &Transport) {
		let latency = self.audio_graph.latency(self.master);

		let position = transport.position.to_frames(transport);

		let mut click_beat =
			BeatTime::from_frames(position.saturating_sub(latency), transport).beat_floor();

		let end_beat =
			BeatTime::from_frames((position + split.frames).saturating_sub(latency), transport)
				.beat_ceil();

		while click_beat < end_beat {
			let numerator = transport.numerator.get();
			let click = if click_beat.beat().is_multiple_of(numerator.into()) {
				&ON_BAR_CLICK
			} else {
				&OFF_BAR_CLICK
			}
			.as_chunks()
			.0;

			let start = click_beat.to_frames(transport) + latency;

			let write_start = start.saturating_sub(position);
			if write_start >= split.frames {
				return;
			}

			click_beat += BeatTime::BEAT;

			let resample_ratio = 44100.0 / f64::from(transport.sample_rate.get());

			let len = (click.len() as f64 / resample_ratio) as usize;

			let play_pos = position.saturating_sub(start);
			if play_pos >= len {
				continue;
			}

			self.audio_graph
				.for_node_mut(self.master, |_, _, audio, _| {
					resample_cubic(click, resample_ratio, play_pos)
						.take(len - play_pos)
						.zip(&mut audio[split.offset..][write_start..])
						.for_each(|([l, r], audio)| {
							audio[0] += l;
							audio[1] += r;
						});
				});
		}
	}

	fn audio_preview(&mut self, frames: usize) {
		let Some(audio_preview) = &mut self.audio_preview else {
			return;
		};

		let has_ended = self
			.audio_graph
			.for_node_mut(self.master, |_, state, audio, _| {
				let sample = &state.samples[&audio_preview.sample];

				let play_pos = audio_preview.cursor.to_frames(&state.transport);
				let len = sample.len(&state.transport).to_frames(&state.transport);

				let resample_ratio = 1.0 / sample.resample_ratio(&state.transport);

				resample_cubic(&sample.samples, resample_ratio, play_pos)
					.take(len - play_pos)
					.zip(&mut audio[..frames])
					.for_each(|([l, r], audio)| {
						audio[0] += l;
						audio[1] += r;
					});

				audio_preview.cursor += SecondsTime::from_frames(frames, &state.transport);

				play_pos + frames >= len
			});

		if has_ended {
			self.updates
				.push(Update::AudioPreviewEnded(audio_preview.version()));
			self.audio_preview = None;
		}
	}

	fn read_in(&mut self, midi_input: &[TimedMidiAction<u64>], audio_input: &[f32]) {
		self.state_mut().audio_input[..audio_input.len()].copy_from_slice(audio_input);

		self.state_mut().midi_input.clear();
		for &action in midi_input {
			trace!("{action:?}");

			match action.action {
				MidiAction::NoteOn(channel, key, velocity) => {
					if let Some(velocity) =
						self.state_mut().playing.insert((channel, key), velocity)
					{
						self.state_mut().midi_input.push(TimedMidiAction {
							ts: action.ts,
							action: MidiAction::NoteOff(channel, key, velocity),
						});
					}

					self.state_mut().midi_input.push(action);
				}
				MidiAction::NoteOff(channel, key, _) => {
					if self.state_mut().playing.remove(&(channel, key)).is_some() {
						self.state_mut().midi_input.push(action);
					}
				}
			}
		}
	}

	fn write_out(
		&mut self,
		mut midi_output: Option<&mut MidiOutputConnection>,
		audio_output: &mut [f32],
	) {
		self.audio_graph
			.for_each_node(|node, state, audio, events| {
				let output = node.output();

				if output.enable_midi
					&& output.midi != 0
					&& let Some(midi_output) = midi_output.as_deref_mut()
				{
					'events: for &event in events {
						for channel in 0..16 {
							if output.midi & (1 << channel) != 0 {
								let buf = match event {
									Event::On { key, velocity, .. } => [
										0x90 | channel,
										key,
										(velocity * 127.0).round().max(1.0) as u8,
									],
									Event::Off { key, velocity, .. } => {
										[0x80 | channel, key, (velocity * 127.0).round() as u8]
									}
									Event::ParamValue { .. } => continue 'events,
								};

								if let Err(err) = midi_output.send(&buf) {
									warn!("{err}");
								}
							}
						}
					}
				}

				let output_channels = state.transport.output_channels.get();
				if output.enable_audio && output.fits_in(output_channels) {
					for (frame, &[l, r]) in audio_output
						.chunks_exact_mut(output_channels.into())
						.zip(audio)
					{
						if output.left == output.right {
							frame[usize::from(output.left)] += (l + r) / 2.0;
						} else {
							frame[usize::from(output.left)] += l;
							frame[usize::from(output.right)] += r;
						}
					}
				}
			});

		if self.transport().playing {
			*self.transport_mut() = self.transport().split_loop(
				audio_output.len() / self.transport().output_channels.get() as usize,
				|split, _| {
					self.updates.push(Update::Recorded(split.frames));
					if let Some(position) = split.going_to_wrap_to {
						self.updates.push(Update::RecordingInterrupted(position));
					}
				},
			);
		}
	}

	pub fn render(
		&mut self,
		pool: &mut ThreadPool,
		node: NodeId,
		beat_range: BeatRange,
		mut samples_fn: impl FnMut(&[[f32; 2]]),
		mut progress_fn: impl FnMut(f64),
	) {
		let old = *self.transport();
		self.audio_graph.reset();
		self.state_mut().reset();

		self.transport_mut().position = SecondsTime::ZERO;
		self.transport_mut().playing = true;
		self.state_mut().render_mode = RenderMode::Offline;

		let buffer_size = self.transport().frames.get() as usize;
		let mut audio = boxed_slice![[0.0; 2]; buffer_size];
		let buffer_size = SecondsTime::from_frames(buffer_size, self.transport());

		let range_start = beat_range.start().to_seconds_time(self.transport());
		let range_len = beat_range.len().to_seconds_time(self.transport());

		let mut render_start;
		let mut render_end;

		while {
			render_start = range_start
				+ SecondsTime::from_frames(self.audio_graph.latency(node), self.transport());
			render_end = render_start + range_len;
			self.transport().position < render_start
		} {
			let diff = buffer_size.min(render_start - self.transport().position);
			let diff_frames = diff.to_frames(self.transport());

			self.audio_graph
				.process_subtree(pool, node, &mut audio[..diff_frames]);

			self.transport_mut().position += diff;
			progress_fn(self.transport().position / render_end);
		}

		while {
			render_start = range_start
				+ SecondsTime::from_frames(self.audio_graph.latency(node), self.transport());
			render_end = render_start + range_len;
			self.transport().position < render_end
		} {
			let diff = buffer_size.min(render_end - self.transport().position);
			let diff_frames = diff.to_frames(self.transport());

			self.audio_graph
				.process_subtree(pool, node, &mut audio[..diff_frames]);

			samples_fn(&audio[..diff_frames]);

			self.transport_mut().position += diff;
			progress_fn(self.transport().position / render_end);
		}

		*self.transport_mut() = old;
		self.state_mut().render_mode = RenderMode::Realtime;
		self.audio_graph.reset();

		self.audio_graph
			.for_each_node_mut(|node, _, _, _| node.collect_updates(&mut self.updates));
		self.updates
			.push(Update::RecordingInterrupted(self.transport().position));
	}

	fn state(&self) -> &State {
		self.audio_graph.state()
	}

	fn state_mut(&mut self) -> &mut State {
		self.audio_graph.state_mut()
	}

	fn transport(&self) -> &Transport {
		&self.state().transport
	}

	fn transport_mut(&mut self) -> &mut Transport {
		&mut self.state_mut().transport
	}
}

enum Action {
	SendProcessor(oneshot::Sender<AudioThread>, PullSlot<AudioThread>),
	SendProcessorAndPool(
		oneshot::Sender<(AudioThread, ThreadPool)>,
		PullSlot<(PullSlot<AudioThread>, ThreadPool)>,
	),
}

impl PullSlot<(PullSlot<AudioThread>, ThreadPool)> {
	pub fn process(
		&mut self,
		midi_input: &[TimedMidiAction<u64>],
		mut midi_output: Option<&mut MidiOutputConnection>,
		audio_input: &[f32],
		audio_output: &mut [f32],
	) {
		let Some((slot, pool)) = self.try_recv() else {
			return;
		};

		let Some(processor) = slot.try_recv() else {
			return;
		};

		let Some(action) = processor.process(
			pool,
			midi_input,
			midi_output.as_deref_mut(),
			audio_input,
			audio_output,
		) else {
			return;
		};

		match action {
			Action::SendProcessor(sender, receiver) => {
				let PullSlot::Full(processor) = std::mem::replace(slot, receiver) else {
					unreachable!();
				};

				sender.send(processor).unwrap();

				self.process(midi_input, midi_output, audio_input, audio_output);
			}
			Action::SendProcessorAndPool(sender, receiver) => {
				let Self::Full((PullSlot::Full(processor), pool)) =
					std::mem::replace(self, receiver)
				else {
					unreachable!();
				};

				sender.send((processor, pool)).unwrap();

				self.process(midi_input, midi_output, audio_input, audio_output);
			}
		}
	}
}
