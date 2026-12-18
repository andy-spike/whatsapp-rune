use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ToastPhase {
    #[default]
    Pending,
    Active {
        created_at: f64,
    },
}

impl ToastPhase {
    pub fn created_at(self) -> Option<f64> {
        match self {
            Self::Pending => None,
            Self::Active { created_at } => Some(created_at),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastEntry {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    pub phase: ToastPhase,
}

pub(crate) fn insert_soft_breaks(input: &str, max_run: usize) -> String {
    let mut out = String::with_capacity(input.len());
    let mut run = 0usize;
    for ch in input.chars() {
        if ch.is_whitespace() {
            run = 0;
            out.push(ch);
        } else {
            if run >= max_run {
                out.push('\u{200B}');
                run = 0;
            }
            out.push(ch);
            run += 1;
        }
    }
    out
}

impl AppUiState {
    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let id = self.toasts.next_toast_id;
        self.toasts.next_toast_id = self.toasts.next_toast_id.wrapping_add(1);
        let raw = message.into();
        let clamped = if raw.chars().count() > 120 {
            let mut s: String = raw.chars().take(119).collect();
            s.push('…');
            s
        } else {
            raw
        };
        let wrapped = insert_soft_breaks(&clamped, 28);
        self.toasts.entries.push(ToastEntry {
            id,
            message: wrapped,
            is_error,
            phase: ToastPhase::Pending,
        });
        if self.toasts.entries.len() > 3 {
            self.toasts.entries.remove(0);
        }
    }

    pub fn expire_toasts(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.toasts.entries.is_empty() {
            tx.cancel_wake(TOAST_WAKE_KEY);
            return false;
        }
        for toast in &mut self.toasts.entries {
            if toast.phase == ToastPhase::Pending {
                toast.phase = ToastPhase::Active { created_at: now };
            }
        }
        let before = self.toasts.entries.len();
        self.toasts.entries.retain(|t| match t.phase {
            ToastPhase::Pending => true,
            ToastPhase::Active { created_at } => now - created_at < TOAST_LIFETIME_SECS,
        });
        let removed = self.toasts.entries.len() != before;
        if let Some(earliest) = self
            .toasts
            .entries
            .iter()
            .filter_map(|t| t.phase.created_at().map(|at| at + TOAST_LIFETIME_SECS))
            .reduce(f64::min)
        {
            tx.wake_at_key(TOAST_WAKE_KEY, earliest);
        } else {
            tx.cancel_wake(TOAST_WAKE_KEY);
        }
        removed
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.entries.retain(|t| t.id != id);
    }
}

pub struct ToastState {
    pub entries: Vec<ToastEntry>,
    pub next_toast_id: u64,
}

impl Default for ToastState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            next_toast_id: 1,
        }
    }
}
