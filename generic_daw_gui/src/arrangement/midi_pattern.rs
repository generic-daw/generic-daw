use generic_daw_core::{MidiNote, MidiPatternId, Transport, time::BeatTime};
use std::{path::Path, sync::Arc};

#[derive(Clone, Debug)]
pub struct MidiPattern {
	pub id: MidiPatternId,
	pub notes: Vec<MidiNote>,
	pub name: Arc<str>,
	pub refs: usize,
}

impl MidiPattern {
	pub fn len(&self) -> BeatTime {
		self.notes
			.iter()
			.map(|note| note.position.end())
			.max()
			.unwrap_or_default()
	}
}

impl MidiPattern {
	pub fn from_midi(path: &Path, transport: &Transport) -> Option<Self> {
		let name = path.file_name()?.to_str()?;
		let notes =
			generic_daw_core::MidiPattern::parse_midi(&std::fs::read(path).ok()?, transport)?;
		Some(Self::from_notes(notes, name))
	}

	pub fn from_notes(notes: Vec<MidiNote>, name: &str) -> Self {
		Self {
			id: MidiPatternId::unique(),
			notes,
			name: name.into(),
			refs: 0,
		}
	}
}
