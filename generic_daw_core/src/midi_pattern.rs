use crate::{
	MidiKey, MidiNote, MidiNoteId, MidiPatternAction, Transport,
	time::{BeatRange, BeatTime, SecondsTime},
};
use midly::{
	Format, MidiMessage, Timing, TrackEventKind,
	num::{u7, u28},
};
use std::collections::HashMap;
use utils::unique_id;

unique_id!(MidiPatternId);

#[derive(Clone, Debug)]
pub struct MidiPattern {
	pub id: MidiPatternId,
	pub notes: HashMap<MidiNoteId, MidiNote>,
}

impl MidiPattern {
	#[must_use]
	pub fn parse_midi(bytes: &[u8], transport: &Transport) -> Option<Vec<MidiNote>> {
		#[repr(Rust, packed)]
		#[derive(Clone, Copy, Default, Eq, PartialEq)]
		struct Entry(u28, u7);

		let (header, tracks) = midly::parse(bytes).ok()?;

		let midi_tick_to_musical_time = |tick: u32| match header.timing {
			Timing::Metrical(ticks_per_beat) => {
				let ticks_per_beat = u32::from(ticks_per_beat.as_int());
				BeatTime::new(
					u64::from(tick / ticks_per_beat),
					((tick % ticks_per_beat) as f32 / ticks_per_beat as f32
						* BeatTime::FACTOR as f32) as u64,
				)
			}
			Timing::Timecode(fps, subframe) => SecondsTime::from_float(
				f64::from(tick) / f64::from(fps.as_f32()) / f64::from(subframe),
			)
			.to_beat_time(transport),
		};

		let mut notes = Vec::new();
		let mut playing = [[None; 128]; 16];

		let mut time = u28::new(0);
		for track in tracks {
			let track = track.ok()?;
			for event in track {
				let event = event.ok()?;

				time += event.delta;

				match event.kind {
					TrackEventKind::Midi {
						message: MidiMessage::NoteOn { key, vel },
						channel,
					} if vel != 0 => {
						playing[usize::from(channel.as_int())][usize::from(key.as_int())]
							.get_or_insert(Entry(time, vel));
					}
					TrackEventKind::Midi {
						message: MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. },
						channel,
					} => {
						if let Some(Entry(start, vel)) =
							playing[usize::from(channel.as_int())][usize::from(key.as_int())].take()
						{
							notes.push(MidiNote {
								key: MidiKey(key.as_int()),
								velocity: f32::from(vel.as_int()) / 127.0,
								position: BeatRange::new(
									midi_tick_to_musical_time(start.as_int()),
									midi_tick_to_musical_time(time.as_int()),
								),
								id: MidiNoteId::unique(),
							});
						}
					}
					_ => {}
				}
			}

			for (entry, key) in playing
				.iter_mut()
				.flat_map(|playing| playing.iter_mut().zip(0..))
			{
				if let Some(Entry(start, vel)) = std::mem::take(entry) {
					notes.push(MidiNote {
						key: MidiKey(key),
						velocity: f32::from(vel.as_int()) / 127.0,
						position: BeatRange::new(
							midi_tick_to_musical_time(start.as_int()),
							midi_tick_to_musical_time(time.as_int()),
						),
						id: MidiNoteId::unique(),
					});
				}
			}

			if header.format == Format::Parallel {
				time = u28::new(0);
			}
		}

		Some(notes)
	}

	pub fn apply(&mut self, action: MidiPatternAction) {
		match action {
			MidiPatternAction::Add(note) => _ = self.notes.insert(note.id, note),
			MidiPatternAction::Remove(id) => _ = self.notes.remove(&id),
			MidiPatternAction::ChangeKey(id, key) => self.notes.get_mut(&id).unwrap().key = key,
			MidiPatternAction::ChangeVelocity(id, velocity) => {
				self.notes.get_mut(&id).unwrap().velocity = velocity;
			}
			MidiPatternAction::MoveTo(id, pos) => {
				self.notes.get_mut(&id).unwrap().position.move_to(pos);
			}
			MidiPatternAction::TrimStartTo(id, pos) => {
				self.notes.get_mut(&id).unwrap().position.trim_start_to(pos);
			}
			MidiPatternAction::TrimEndTo(id, pos) => {
				self.notes.get_mut(&id).unwrap().position.trim_end_to(pos);
			}
		}
	}
}
