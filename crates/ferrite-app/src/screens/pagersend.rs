//! Report 2b: the pager's send side. The screen fills [`Pager::send`] in; the transmit task in the firmware keys
//! the radio, hands the job to the DSP task and unkeys when the page is out (the SSTV path, same channel).

/// A page waiting to go out.
pub struct Pager {
    /// What to send (address, function, speed, text); taken by the transmit task.
    pub send: Option<ferrite_core::pocsagtx::Job>,
    /// The operator stopped it.
    pub stop: bool,
    /// The page's text, as typed on the text page (ASCII, 40 bytes).
    pub text: [u8; 40],
    /// How much of [`Pager::text`] is used.
    pub n: u8,
    /// Orjux (beta21): the pager's phase setting, "反" (true) sends the complement of standard POCSAG. Default
    /// "正" as almost every pager is programmed; key 6 on the pager page toggles it while testing.
    pub phase: bool,
    /// Orjux (beta22): the pager's 编组 (POCSAG's two function bits / sub-RIC A-D): 0 = auto (numeric body -> A,
    /// alpha body -> D), 1..=4 = fixed A/B/C/D (function 0..3). Key 7 on the pager page cycles it.
    pub group: u8,
}

impl Pager {
    /// Short name for [`Pager::group`] as shown on the BB 机 page.
    pub fn group_name(&self) -> &'static str {
        match self.group {
            1 => "A",
            2 => "B",
            3 => "C",
            4 => "D",
            _ => "自动",
        }
    }
}

impl Default for Pager {
    fn default() -> Self {
        Pager { send: None, stop: false, text: [0; 40], n: 0, phase: false, group: 0 }
    }
}

impl crate::App {
    /// Orjux (Dec 12 2026): the slot a page goes out on. The pager's own channel: slot C while pager mode holds
    /// it on the pager frequency (the BB 机 page turns the mode on as it opens). Without pager mode C is on a
    /// channel of its own, so the page would go out somewhere else: the active slot's channel then, as before.
    pub fn page_slot(&self) -> u8 {
        if self.pager_on() {
            crate::aprs::APRS_SLOT
        } else {
            self.active()
        }
    }
}
