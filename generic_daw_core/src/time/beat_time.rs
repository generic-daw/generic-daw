use crate::{
	Transport,
	time::{SecondsTime, fixed_point::FixedPoint},
};
use std::ops::{
	Add, AddAssign, Div, DivAssign, Mul, MulAssign, Shl, ShlAssign, Shr, ShrAssign, Sub, SubAssign,
};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BeatTime(FixedPoint);

impl BeatTime {
	pub const ZERO: Self = Self::new(0, 0);
	pub const BEAT: Self = Self::new(1, 0);
	pub const TICK: Self = Self::new(0, 1);

	pub const FACTOR: u64 = FixedPoint::FACTOR;

	#[must_use]
	pub const fn new(beat: u64, tick: u64) -> Self {
		Self(FixedPoint::new(beat, tick))
	}

	#[must_use]
	pub const fn from_bits(bits: u64) -> Self {
		Self(FixedPoint::from_bits(bits))
	}

	#[must_use]
	pub const fn to_bits(self) -> u64 {
		self.0.to_bits()
	}

	#[must_use]
	pub const fn from_float(val: f64) -> Self {
		Self(FixedPoint::from_float(val))
	}

	#[must_use]
	pub const fn to_float(self) -> f64 {
		self.0.to_float()
	}

	#[must_use]
	pub const fn bar(self, transport: &Transport) -> u64 {
		self.beat() / transport.numerator.get() as u64
	}

	#[must_use]
	pub const fn beat(self) -> u64 {
		self.0.unit()
	}

	#[must_use]
	pub const fn beat_in_bar(self, transport: &Transport) -> u64 {
		self.beat() % transport.numerator.get() as u64
	}

	#[must_use]
	pub const fn tick(self) -> u64 {
		self.0.tick()
	}

	#[must_use]
	pub fn from_frames(frames: usize, transport: &Transport) -> Self {
		SecondsTime::from_frames(frames, transport).to_beat_time(transport)
	}

	#[must_use]
	pub fn to_frames(self, transport: &Transport) -> usize {
		self.to_seconds_time(transport).to_frames(transport)
	}

	#[must_use]
	pub fn to_clap(self) -> clap_host::BeatTime {
		clap_host::BeatTime::from_float(self.to_float())
	}

	#[must_use]
	pub fn to_seconds_time(self, transport: &Transport) -> SecondsTime {
		SecondsTime::from_bits(
			(self.add_swing(transport).to_bits() * 60).div_ceil(transport.bpm.get().into()),
		)
	}

	#[must_use]
	pub const fn checked_sub(self, other: Self) -> Option<Self> {
		if let Some(bits) = self.0.checked_sub(other.0) {
			Some(Self(bits))
		} else {
			None
		}
	}

	#[must_use]
	pub const fn saturating_sub(self, other: Self) -> Self {
		Self(self.0.saturating_sub(other.0))
	}

	#[must_use]
	pub const fn abs_diff(self, other: Self) -> Self {
		Self(self.0.abs_diff(other.0))
	}

	#[must_use]
	pub const fn floor(self, modulo: Self) -> Self {
		Self(self.0.floor(modulo.0))
	}

	#[must_use]
	pub const fn ceil(self, modulo: Self) -> Self {
		Self(self.0.ceil(modulo.0))
	}

	#[must_use]
	pub const fn round(self, modulo: Self) -> Self {
		Self(self.0.round(modulo.0))
	}

	#[must_use]
	pub const fn beat_floor(self) -> Self {
		self.floor(Self::BEAT)
	}

	#[must_use]
	pub const fn beat_ceil(self) -> Self {
		self.ceil(Self::BEAT)
	}

	#[must_use]
	pub const fn beat_round(self) -> Self {
		self.round(Self::BEAT)
	}

	#[must_use]
	pub const fn bar_floor(self, transport: &Transport) -> Self {
		self.floor(Self::new(transport.numerator.get() as u64, 0))
	}

	#[must_use]
	pub const fn bar_ceil(self, transport: &Transport) -> Self {
		self.ceil(Self::new(transport.numerator.get() as u64, 0))
	}

	#[must_use]
	pub const fn bar_round(self, transport: &Transport) -> Self {
		self.round(Self::new(transport.numerator.get() as u64, 0))
	}

	#[expect(clippy::similar_names)]
	pub(super) fn add_swing(self, transport: &Transport) -> Self {
		let interval = Self::BEAT / (u64::from(transport.swing.is_sign_positive()) + 1);
		let swing = transport.swing.abs();
		let full = self.floor(interval);
		let part = self - full;
		let swung = part.min(interval * 0.5) * (swing * 2.0)
			+ part.saturating_sub(interval * 0.5) * ((1.0 - swing) * 2.0);
		full + swung
	}

	pub(super) fn remove_swing(self, transport: &Transport) -> Self {
		let interval = Self::BEAT / (u64::from(transport.swing.is_sign_positive()) + 1);
		let swing = transport.swing.abs();
		let full = self.floor(interval);
		let part = self - full;
		let straight = part.min(interval * swing) / (swing * 2.0)
			+ part.saturating_sub(interval * swing) / ((1.0 - swing) * 2.0);
		full + straight
	}
}

impl Add for BeatTime {
	type Output = Self;

	fn add(self, rhs: Self) -> Self::Output {
		Self(self.0 + rhs.0)
	}
}

impl AddAssign for BeatTime {
	fn add_assign(&mut self, rhs: Self) {
		self.0 += rhs.0;
	}
}

impl Sub for BeatTime {
	type Output = Self;

	fn sub(self, rhs: Self) -> Self::Output {
		Self(self.0 - rhs.0)
	}
}

impl SubAssign for BeatTime {
	fn sub_assign(&mut self, rhs: Self) {
		self.0 -= rhs.0;
	}
}

impl Mul<u64> for BeatTime {
	type Output = Self;

	fn mul(self, rhs: u64) -> Self::Output {
		Self(self.0 * rhs)
	}
}

impl MulAssign<u64> for BeatTime {
	fn mul_assign(&mut self, rhs: u64) {
		self.0 *= rhs;
	}
}

impl Mul<f64> for BeatTime {
	type Output = Self;

	fn mul(self, rhs: f64) -> Self::Output {
		Self(self.0 * rhs)
	}
}

impl MulAssign<f64> for BeatTime {
	fn mul_assign(&mut self, rhs: f64) {
		self.0 *= rhs;
	}
}

impl Div<u64> for BeatTime {
	type Output = Self;

	fn div(self, rhs: u64) -> Self::Output {
		Self(self.0 / rhs)
	}
}

impl DivAssign<u64> for BeatTime {
	fn div_assign(&mut self, rhs: u64) {
		self.0 /= rhs;
	}
}

impl Div<f64> for BeatTime {
	type Output = Self;

	fn div(self, rhs: f64) -> Self::Output {
		Self(self.0 / rhs)
	}
}

impl DivAssign<f64> for BeatTime {
	fn div_assign(&mut self, rhs: f64) {
		self.0 /= rhs;
	}
}

impl Div for BeatTime {
	type Output = f64;

	fn div(self, rhs: Self) -> Self::Output {
		self.0 / rhs.0
	}
}

impl Shl<u8> for BeatTime {
	type Output = Self;

	fn shl(self, rhs: u8) -> Self {
		Self(self.0 << rhs)
	}
}

impl ShlAssign<u8> for BeatTime {
	fn shl_assign(&mut self, rhs: u8) {
		self.0 <<= rhs;
	}
}

impl Shr<u8> for BeatTime {
	type Output = Self;

	fn shr(self, rhs: u8) -> Self::Output {
		Self(self.0 >> rhs)
	}
}

impl ShrAssign<u8> for BeatTime {
	fn shr_assign(&mut self, rhs: u8) {
		self.0 >>= rhs;
	}
}
