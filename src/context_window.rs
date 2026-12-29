//! Keep a contiguous suffix of complete, newest-first context records.

pub(crate) struct ContextWindow {
    records: Vec<String>,
    remaining: usize,
    omitted: bool,
}

impl ContextWindow {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            records: Vec::new(),
            remaining: budget,
            omitted: false,
        }
    }

    /// Returns false when this record and every older one should stay out.
    pub(crate) fn push(&mut self, record: String) -> bool {
        if record.len() > self.remaining {
            self.omitted = true;
            return false;
        }
        self.remaining -= record.len();
        self.records.push(record);
        true
    }

    pub(crate) fn finish(mut self, note: &str) -> (String, usize) {
        let mut context = String::new();
        if self.omitted {
            while self.remaining < note.len() {
                let Some(oldest) = self.records.pop() else {
                    break;
                };
                self.remaining += oldest.len();
            }
            if self.remaining >= note.len() {
                context.push_str(note);
            }
        }
        let retained = self.records.len();
        for record in self.records.into_iter().rev() {
            context.push_str(&record);
        }
        (context, retained)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_whole_records_in_chronological_order_and_reserves_the_omission_note() {
        let mut window = ContextWindow::new(19);
        assert!(window.push("new 😀\n".into()));
        assert!(window.push("older\n".into()));
        assert!(!window.push("too old\n".into()));
        assert_eq!(window.finish("[more]\n"), ("[more]\nnew 😀\n".into(), 1));

        let mut short = ContextWindow::new(10);
        assert!(short.push("new\n".into()));
        assert!(short.push("old\n".into()));
        assert_eq!(short.finish("[more]\n"), ("old\nnew\n".into(), 2));
    }
}
