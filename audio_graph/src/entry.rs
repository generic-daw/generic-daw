use crate::{NodeId, NodeImpl};
use dsp::DelayLine;
use std::{
	collections::{HashMap, HashSet},
	num::NonZero,
	sync::{RwLock, RwLockReadGuard, RwLockWriteGuard, SyncView, atomic::AtomicUsize},
};
use utils::{NoDebug, boxed_slice};

#[derive(Debug)]
pub struct Incoming<Node: NodeImpl> {
	pub delay_line: DelayLine,
	pub events: Vec<Node::Event>,
	pub mix: f32,
}

impl<Node: NodeImpl> Default for Incoming<Node> {
	fn default() -> Self {
		Self {
			delay_line: DelayLine::default(),
			events: Vec::new(),
			mix: 1.0,
		}
	}
}

#[derive(Debug)]
pub struct Entry<Node: NodeImpl> {
	node: RwLock<Data<Node>>,
	pub indegree: AtomicUsize,
}

#[derive(Debug)]
pub struct Data<Node: NodeImpl> {
	pub node: SyncView<Node>,
	pub incoming: HashMap<NodeId, Incoming<Node>>,
	pub outgoing: HashSet<NodeId>,
	pub audio: NoDebug<Box<[[f32; 2]]>>,
	pub events: Vec<Node::Event>,
	pub latency: usize,
}

impl<Node: NodeImpl> Entry<Node> {
	pub fn new(node: Node, max_frames: NonZero<u32>) -> Self {
		Self {
			node: RwLock::new(Data {
				node: SyncView::new(node),
				incoming: HashMap::new(),
				outgoing: HashSet::new(),
				audio: boxed_slice![[0.0; 2]; max_frames.get() as usize].into(),
				events: Vec::new(),
				latency: 0,
			}),
			indegree: AtomicUsize::new(0),
		}
	}

	pub fn change_max_frames(&mut self, max_frames: NonZero<u32>) {
		self.get_mut().audio = boxed_slice![[0.0; 2]; max_frames.get() as usize].into();
	}

	pub fn into_node(self) -> Node {
		self.node.into_inner().unwrap().node.into_inner()
	}

	pub fn get_mut(&mut self) -> &mut Data<Node> {
		self.node.get_mut().unwrap()
	}

	pub fn read_uncontended(&self) -> RwLockReadGuard<'_, Data<Node>> {
		self.node.try_read().expect("this is always uncontended")
	}

	pub fn write_uncontended(&self) -> RwLockWriteGuard<'_, Data<Node>> {
		self.node.try_write().expect("this is always uncontended")
	}
}
