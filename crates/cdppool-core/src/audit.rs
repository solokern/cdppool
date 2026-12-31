//! What is wrong with a page, without looking at a picture of it.

#![forbid(unsafe_code)]

use crate::{
    Error, Result,
    json::Json,
    page::{Journal, MAX_PER_CHECK, Page},
    text::line,
};
use std::collections::BTreeMap;

const BROKEN_IMAGE: &str = "broken_image";

/// One problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The kind of problem, such as `small_target`. The names do not change between versions.
    pub check: String,
    /// The element as a selector with the start of its text, or a place in the source.
    pub location: String,
    /// What is wrong with it, with numbers.
    pub detail: String,
}

/// All problems of a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Audit {
    /// At most 25 of each kind, and the same problem only once.
    pub findings: Vec<Finding>,
    /// How many there are of each kind.
    pub counts: BTreeMap<String, u64>,
}

/// Measures the page. The script runs where the page cannot reach it.
pub(crate) fn measure(page: &mut Page<'_>) -> Result<Audit> {
    let result = page.inspect(include_str!("js/audit.js"))?;
    let Some(Json::Obj(counts)) = result.at("counts") else {
        return Err(Error::page("the page could not be inspected"));
    };
    let finding = |item: &Json| {
        let text = |key| line(item.text(key).unwrap_or_default());
        Finding {
            check: text("check"),
            location: text("where"),
            detail: text("detail"),
        }
    };
    let counts = counts.iter().filter_map(|(check, _)| {
        let count = result.whole(&format!("counts.{check}"))?;
        Some((line(check), count))
    });
    Ok(Audit {
        findings: result.list("findings").iter().map(finding).collect(),
        counts: counts.collect(),
    })
}

impl Audit {
    /// Puts what went wrong while the page was open in front.
    pub(crate) fn with(mut self, journal: &mut Journal) -> Self {
        self.forget_blocked_images(journal);
        let mut issues = std::mem::take(&mut journal.issues);
        // What happens at the same time arrives in any order, and the answer should not change with
        // it. Messages from the same place stay in theirs.
        issues.sort_by(|a, b| (a.check, &a.location).cmp(&(b.check, &b.location)));
        let issues = issues.into_iter().map(|issue| Finding {
            check: issue.check.to_owned(),
            location: issue.location,
            detail: issue.detail,
        });
        self.findings = issues.chain(self.findings).collect();
        for (check, count) in &journal.counts {
            *self.counts.entry((*check).to_owned()).or_default() += count;
        }
        self.counts.retain(|_, count| *count > 0);
        self
    }

    /// An image that the rules have refused is not broken. The script cannot know which ones those
    /// are, so it lists more images than anybody wants to read, and the list is cut off here.
    fn forget_blocked_images(&mut self, journal: &Journal) {
        let (mut dropped, mut left) = (0, 0);
        self.findings.retain(|finding| {
            if finding.check != BROKEN_IMAGE {
                return true;
            }
            if journal.may_have_blocked_image(&finding.detail) {
                dropped += 1;
                return false;
            }
            left += 1;
            left <= MAX_PER_CHECK
        });
        if left == 0 {
            // Nothing is known about images that were counted but not listed.
            self.counts.remove(BROKEN_IMAGE);
        } else if let Some(count) = self.counts.get_mut(BROKEN_IMAGE) {
            *count = count.saturating_sub(dropped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An audit of a page with these images, none of which has a picture.
    fn broken(urls: impl Iterator<Item = String>, others: u64) -> Audit {
        let finding = |url: String| Finding {
            check: BROKEN_IMAGE.into(),
            location: "img".into(),
            detail: url.chars().take(200).collect(),
        };
        let findings: Vec<_> = urls.map(finding).collect();
        let count = findings.len() as u64 + others;
        Audit {
            findings,
            counts: BTreeMap::from([(BROKEN_IMAGE.into(), count)]),
        }
    }

    #[test]
    fn refused_images_are_not_broken_however_many_there_are() {
        // The first 200 characters differ, and the rest is not reported.
        let remote = |n: usize| format!("https://x/{n}/{}", "a".repeat(400));
        let local = |n: usize| format!("http://localhost/{n}.png");
        let mut journal = Journal::default();
        for n in 0..60 {
            journal.note_blocked_image(&remote(n));
        }
        let audit = broken((0..60).map(remote), 0).with(&mut journal);
        assert_eq!(audit, Audit::default());
        // Also if the script has not even listed all of them.
        let audit = broken((0..60).map(remote), 9).with(&mut journal);
        assert_eq!(audit, Audit::default());

        // What is really broken is found behind them.
        let urls = (0..60).map(remote).chain((0..30).map(local));
        let audit = broken(urls, 0).with(&mut journal);
        assert_eq!(audit.counts, BTreeMap::from([(BROKEN_IMAGE.into(), 30)]));
        assert_eq!(audit.findings.len(), MAX_PER_CHECK);
        assert_eq!(audit.findings[0].detail, local(0));
    }
}
