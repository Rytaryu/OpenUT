use crate::loss::LossConfig;
use crate::report::{Chain, Loss};

pub(crate) fn link(losses: &mut [Loss], good_before: &[bool], config: &LossConfig) {
    for index in 0..losses.len() {
        let same = index > 0
            && losses[index].session == losses[index - 1].session
            && losses[index].start.micros >= losses[index - 1].end.micros
            && crate::window::seconds(losses[index - 1].end.micros, losses[index].start.micros)
                < config.chain_gap_s
            && !good_before[index];
        if same {
            losses[index].chain = losses[index - 1].chain;
            losses[index].in_chain = true;
        } else {
            losses[index].chain = losses[index].id;
            losses[index].in_chain = false;
        }
    }
}
pub(crate) fn summarize(losses: &[Loss]) -> Vec<Chain> {
    let mut chains: Vec<Chain> = Vec::new();
    for loss in losses {
        if let Some(chain) = chains.last_mut().filter(|chain| chain.id == loss.chain) {
            chain.end = loss.end;
            chain.losses += 1;
            chain.lost_s += loss.duration_s;
        } else {
            chains.push(Chain {
                id: loss.chain,
                session: loss.session,
                start: loss.start,
                end: loss.end,
                losses: 1,
                lost_s: loss.duration_s,
                kind: loss.kind,
            });
        }
    }
    chains
}
