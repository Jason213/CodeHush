//! 麦克风的有序发送通道：音频帧和麦克风的请求在这里排成一队，按进队的先后发出。
//!
//! “结束说话”因此不会越过它前面已经采到的帧。网络卡住时音频帧最多攒 0.5 秒，再多就丢最旧的；请求不丢。

use std::collections::VecDeque;
use std::sync::Mutex;

use tokio::sync::Notify;

/// 队列里最多留多少帧音频(0.5 秒)。
const MAX_QUEUED_FRAMES: usize = 50;

enum Item {
    Frame(Vec<u8>),
    Request(Vec<u8>),
}

/// 有序发送通道的队列。
#[derive(Default)]
pub(crate) struct Lane {
    items: Mutex<VecDeque<Item>>,
    ready: Notify,
}

impl Lane {
    fn items(&self) -> std::sync::MutexGuard<'_, VecDeque<Item>> {
        self.items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 排进一帧音频。队列里已有 50 帧时先丢掉最旧的一帧。
    pub(crate) fn push_frame(&self, bytes: Vec<u8>) {
        {
            let mut items = self.items();
            let is_frame = |item: &Item| matches!(item, Item::Frame(_));
            if items.iter().filter(|item| is_frame(item)).count() >= MAX_QUEUED_FRAMES
                && let Some(oldest) = items.iter().position(is_frame)
            {
                items.remove(oldest);
            }
            items.push_back(Item::Frame(bytes));
        }
        self.ready.notify_one();
    }

    /// 排进一个请求。请求从不被丢弃。
    pub(crate) fn push_request(&self, bytes: Vec<u8>) {
        self.items().push_back(Item::Request(bytes));
        self.ready.notify_one();
    }

    /// 丢掉还没发出的音频帧，请求留着。取消说话时用。
    pub(crate) fn drop_frames(&self) {
        self.items().retain(|item| matches!(item, Item::Request(_)));
    }

    /// 取出最早的一项；队列空时等到有为止。
    pub(crate) async fn next(&self) -> Vec<u8> {
        loop {
            let next = self.items().pop_front();
            match next {
                Some(Item::Frame(bytes) | Item::Request(bytes)) => return bytes,
                None => self.ready.notified().await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn drain(lane: &Lane) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while lane.items().front().is_some() {
            out.push(lane.next().await);
        }
        out
    }

    #[tokio::test]
    async fn everything_leaves_in_the_order_it_came() {
        let lane = Lane::default();
        lane.push_request(vec![100]);
        lane.push_frame(vec![1]);
        lane.push_frame(vec![2]);
        lane.push_request(vec![101]);

        assert_eq!(drain(&lane).await, [vec![100], vec![1], vec![2], vec![101]]);
    }

    #[tokio::test]
    async fn a_full_queue_drops_the_oldest_frame_but_never_a_request() {
        let lane = Lane::default();
        lane.push_frame(vec![0]);
        lane.push_request(vec![200]);
        for index in 1..=60u8 {
            lane.push_frame(vec![index]);
        }
        lane.push_request(vec![201]);

        let out = drain(&lane).await;

        // 61 帧里最旧的 11 帧被丢掉；两个请求都在，而且仍然排在它们后面的帧之前或之后的原位。
        let frames: Vec<u8> = out
            .iter()
            .map(|bytes| bytes[0])
            .filter(|byte| *byte < 200)
            .collect();
        assert_eq!(frames, (11..=60).collect::<Vec<u8>>());
        assert_eq!(out.first(), Some(&vec![200]));
        assert_eq!(out.last(), Some(&vec![201]));
    }

    #[tokio::test]
    async fn dropping_frames_keeps_the_requests() {
        let lane = Lane::default();
        lane.push_frame(vec![1]);
        lane.push_request(vec![200]);
        lane.push_frame(vec![2]);

        lane.drop_frames();

        assert_eq!(drain(&lane).await, [vec![200]]);
    }

    #[tokio::test]
    async fn waiting_on_an_empty_queue_wakes_when_something_arrives() {
        let lane = std::sync::Arc::new(Lane::default());
        let waiting = tokio::spawn({
            let lane = lane.clone();
            async move { lane.next().await }
        });
        tokio::task::yield_now().await;

        lane.push_frame(vec![7]);

        assert_eq!(waiting.await.unwrap(), vec![7]);
    }
}
