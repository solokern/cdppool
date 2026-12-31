//! What is wrong with a page, without looking at a picture of it.

#![forbid(unsafe_code)]

use crate::{
    Error, Result,
    json::Json,
    page::{Journal, Page},
    text::line,
};
use std::collections::BTreeMap;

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
        let blocked: Vec<_> = journal.blocked_urls.clone();
        // An image that the rules have refused is not broken.
        let before = self.findings.len();
        self.findings
            .retain(|f| f.check != "broken_image" || !blocked.contains(&f.detail));
        let dropped = (before - self.findings.len()) as u64;
        if let Some(count) = self.counts.get_mut("broken_image") {
            *count = count.saturating_sub(dropped);
        }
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
}
