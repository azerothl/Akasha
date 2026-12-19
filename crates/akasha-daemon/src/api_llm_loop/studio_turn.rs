// The last billed prompt is a lower-cost estimate than serializing the entire
// conversation as one token per byte. Actual usage is still charged separately.
pub(super) fn available(remaining: u64, previous_prompt: u64, completion: u32) -> u32 {
    remaining
        .saturating_sub(previous_prompt)
        .min(u64::from(completion)) as u32
}

#[derive(Default)]
pub(super) struct Review {
    app: bool,
    tests: bool,
    interactive: bool,
    startup_only: bool,

}

impl Review {
    pub(super) fn record(&mut self, path: &str, content: &str) {
        let path = path.replace('\\', "/");
        match path
            .trim_start_matches("workspace:")
            .trim_start_matches('/')
            .trim_start_matches("./")
        {
            "src/App.tsx" => {
                self.app = true;
                self.interactive = content.contains("onSubmit=") || content.contains("onClick=");
            }
            "src/test/studio-startup.test.tsx" => {
                self.tests = true;
                // Recognize the original single smoke test, not arbitrary test suites.
                self.startup_only = content.contains("affiche une interface après démarrage")
                    && content.contains("firstElementChild")
                    && content.matches("test(").count() == 1
                    && !content.contains("it(")
                    && !content.contains("fireEvent")
                    && !content.contains("userEvent");
            }
            _ => {}
        }
    }

    pub(super) fn next(&self) -> Option<&'static str> {
        if !self.app {
            Some("src/App.tsx")
        } else if !self.tests {
            Some("src/test/studio-startup.test.tsx")
        } else {
            None
        }
    }

    pub(super) fn approval_error(&self, notes: &str) -> Option<&'static str> {
        if self.next().is_some() {
            return Some("Lire src/App.tsx et src/test/studio-startup.test.tsx avant approbation.");
        }
        if self.interactive && self.startup_only {
            return Some("Interface interactive avec seulement le test initial de montage. Utiliser changes_requested et demander un test du parcours principal avec assertion du résultat visible.");
        }
        if !notes.contains("App.tsx") || !notes.contains("studio-startup.test.tsx") {
            return Some("Citer App.tsx et studio-startup.test.tsx dans review_notes avec les comportements observÃ©s et les limites des tests.");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budgets() {
        assert_eq!(available(6000, 7500, 4000), 0);
        assert_eq!(available(9000, 7500, 4000), 1500);
        assert_eq!(available(50000, 0, 4000), 4000);
    }
    #[test]
    fn approval_requires_both_observations_and_notes() {
        let mut r = Review::default();
        let notes = "App.tsx et studio-startup.test.tsx";
        r.record("other/src/App.tsx", "");
        assert!(r.approval_error(notes).is_some());
        r.record("workspace:/src/App.tsx", "");
        assert!(r.approval_error(notes).is_some());
        r.record("src/test/studio-startup.test.tsx", "");
        assert!(r.approval_error("OK").is_some());
        assert_eq!(r.approval_error(notes), None);
        r.record("src/App.tsx", "<button onClick={save}>");
        let smoke = "test(affiche une interface après démarrage ... firstElementChild";
        r.record("src/test/studio-startup.test.tsx", smoke);
        assert!(r.approval_error(notes).is_some());
        r.record("src/test/studio-startup.test.tsx", &format!("{smoke} test(click)"));
        assert_eq!(r.approval_error(notes), None);
    }
}
