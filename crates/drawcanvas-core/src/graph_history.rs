//! Session-local node/connection history. Viewports and task records are never
//! historical state. Encoded snapshots bound retained memory independently of
//! the size of individual node allocations.

use crate::api::{CanvasConnection, CanvasDocument, CanvasNode};
use crate::error::{DesktopError, DesktopResult, ErrorCode};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_STEPS: usize = 30;
const MAX_BYTES: usize = 64 * 1024 * 1024;

pub(crate) struct Snapshot(Vec<u8>);

#[derive(Serialize, Deserialize)]
struct Graph {
    nodes: Vec<CanvasNode>,
    connections: Vec<CanvasConnection>,
}

impl Snapshot {
    pub(crate) fn capture(document: &CanvasDocument) -> DesktopResult<Self> {
        #[derive(Serialize)]
        struct GraphRef<'a> {
            nodes: &'a [CanvasNode],
            connections: &'a [CanvasConnection],
        }
        serde_json::to_vec(&GraphRef {
            nodes: &document.nodes,
            connections: &document.connections,
        })
        .map(Self)
        .map_err(|_| history_error())
    }

    pub(crate) fn restore(&self, document: &mut CanvasDocument) -> DesktopResult<()> {
        let graph: Graph = serde_json::from_slice(&self.0).map_err(|_| history_error())?;
        document.nodes = graph.nodes;
        document.connections = graph.connections;
        Ok(())
    }
}

fn history_error() -> DesktopError {
    DesktopError::new(
        ErrorCode::IoError,
        None,
        "画布历史无法读取或编码，当前内容保留",
    )
}

#[derive(Default)]
pub(crate) struct GraphHistory {
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    bytes: usize,
}

impl GraphHistory {
    pub(crate) fn depths(&self) -> (u8, u8) {
        (self.undo.len() as u8, self.redo.len() as u8)
    }

    pub(crate) fn record(&mut self, previous: Snapshot) {
        self.bytes -= self
            .redo
            .iter()
            .map(|snapshot| snapshot.0.len())
            .sum::<usize>();
        self.redo.clear();
        self.bytes += previous.0.len();
        self.undo.push_back(previous);
        Self::trim(&mut self.undo, &mut self.bytes);
    }

    pub(crate) fn peek(&self, redo: bool) -> Option<&Snapshot> {
        if redo {
            self.redo.back()
        } else {
            self.undo.back()
        }
    }

    /// Only called after the candidate document and revision are validated.
    pub(crate) fn moved(&mut self, redo: bool, current: Snapshot) {
        let (source, destination) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let previous = source.pop_back().expect("history candidate checked");
        self.bytes = self.bytes - previous.0.len() + current.0.len();
        destination.push_back(current);
        // Preserve the next source step when possible; discard the oldest
        // snapshots, never the current document, if the byte budget is full.
        Self::trim(destination, &mut self.bytes);
        Self::trim(source, &mut self.bytes);
    }

    fn trim(stack: &mut VecDeque<Snapshot>, bytes: &mut usize) {
        while stack.len() > MAX_STEPS || (*bytes > MAX_BYTES && !stack.is_empty()) {
            *bytes -= stack.pop_front().expect("nonempty history").0.len();
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_history_is_bounded_and_new_edits_drop_redo() {
        let mut history = GraphHistory::default();
        for _ in 0..35 {
            history.record(Snapshot(vec![0; 3]));
        }
        assert_eq!(history.depths(), (30, 0));
        assert_eq!(history.bytes, 90);
        history.moved(false, Snapshot(vec![0; 5]));
        assert_eq!(history.depths(), (29, 1));
        history.record(Snapshot(vec![0; 3]));
        assert_eq!(history.depths(), (30, 0));
        assert_eq!(history.bytes, 90);
        history.record(Snapshot(vec![0; MAX_BYTES]));
        assert_eq!(history.depths(), (1, 0));
        assert_eq!(history.bytes, MAX_BYTES);
        history.clear();
        assert_eq!(history.bytes, 0);
    }
}
