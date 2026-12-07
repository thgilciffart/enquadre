use collections::HashMap;

#[derive(Debug, Hash, PartialEq, Eq)]
pub(crate) enum SerialKind {
    DataDevice,
    InputMethod,
    MouseEnter,
    MousePress,
    KeyPress,
}

#[derive(Debug)]
struct SerialData {
    serial: u32,
}

impl SerialData {
    fn new(value: u32) -> Self {
        Self { serial: value }
    }
}

#[derive(Debug)]
/// Helper for tracking of different serial kinds.
pub(crate) struct SerialTracker {
    serials: HashMap<SerialKind, SerialData>,
    /// The latest key or pointer press, whichever came last.
    latest_press: Option<u32>,
}

impl SerialTracker {
    pub fn new() -> Self {
        Self {
            serials: HashMap::default(),
            latest_press: None,
        }
    }

    pub fn update(&mut self, kind: SerialKind, value: u32) {
        self.serials.insert(kind, SerialData::new(value));
    }

    /// Records the serial of a key or pointer press (not a release) for [`Self::selection_serial`].
    pub fn record_press(&mut self, value: u32) {
        self.latest_press = Some(value);
    }

    /// The serial a selection request (clipboard or primary) should name: the latest key or
    /// pointer press, so copying from a button click names the click rather than an older key
    /// press. Will return 0 if neither has been tracked.
    pub fn selection_serial(&self) -> u32 {
        self.latest_press.unwrap_or(0)
    }

    /// Returns the latest tracked serial of the provided [`SerialKind`]
    ///
    /// Will return 0 if not tracked.
    pub fn get(&self, kind: SerialKind) -> u32 {
        self.serials
            .get(&kind)
            .map(|serial_data| serial_data.serial)
            .unwrap_or(0)
    }
}
