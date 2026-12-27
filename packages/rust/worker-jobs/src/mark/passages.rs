//! Highlighting, commenting and assessing: a job of one unit, named by its
//! motivation.

use xynolog::types::{
    AssessingJobParams, CommentingJobParams, HighlightingJobParams, JobProgressAnalyzing,
    JobProgressCompleteCreated, JobProgressCreatingAnnotations, JobProgressLoading,
    JobProgressMessage, MarkJobDone, Motivation,
};
use xynolog_inference::client::InferenceClient;

use super::unit::{Asks, Seen, Told, Unit};
use super::{Marking, any};
use crate::failure::WorkError;
use crate::reports::{percentage, report};
use crate::work::Ended;

impl<Model: InferenceClient> Marking<'_, Model> {
    pub(super) async fn highlighted(
        &self,
        params: &HighlightingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        self.passages(Motivation::Highlighting, Asks::Highlights(params))
            .await
    }

    pub(super) async fn commented(
        &self,
        params: &CommentingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        self.passages(Motivation::Commenting, Asks::Comments(params))
            .await
    }

    pub(super) async fn assessed(
        &self,
        params: &AssessingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        self.passages(Motivation::Assessing, Asks::Assessments(params))
            .await
    }

    async fn passages(
        &self,
        motivation: Motivation,
        asks: Asks<'_>,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let name = motivation.as_str();
        let say = |percentage, message| self.reports.say(report(percentage, message));
        let analyzing = || JobProgressMessage::JobProgressAnalyzing(JobProgressAnalyzing::new());
        let loading = JobProgressMessage::JobProgressLoading(JobProgressLoading::new());
        say(10.0, loading);
        say(30.0, analyzing());

        let left = self.left(name);
        let (kb, model, cancelled) = (self.at.kb, self.at.model, self.job.cancelled());
        let mut unit = Unit::taken_up(kb, model, self.source, asks, cancelled, left).await?;
        let mut seen = Seen::default();
        // Between 30 and 60, by how far through the text the job is.
        let tell = |told| match told {
            Told::At(share) => say(percentage(30, 30, share), analyzing()),
            Told::Counted(_) | Told::Unchecked | Told::UnderReported(_) => {}
        };
        while let Some(piece) = unit.next(&mut seen, &tell).await? {
            let created = JobProgressCreatingAnnotations::new(piece.cursor.emitted);
            say(
                60.0,
                JobProgressMessage::JobProgressCreatingAnnotations(created),
            );
            self.commit(name, piece.annotations, piece.cursor).await?;
        }
        if !unit.is_finished() {
            // It was asked to stop, partway through its one unit.
            return Ok(Ended::Released(Vec::new()));
        }
        let counts = unit.counts;
        let created = JobProgressCompleteCreated::new(counts.emitted, motivation);
        say(
            100.0,
            JobProgressMessage::JobProgressCompleteCreated(created),
        );
        Ok(Ended::Completed(MarkJobDone {
            errors: any(counts.errors),
            ..MarkJobDone::new(counts.found)
        }))
    }
}
