// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/ring_buffer.py`: a fixed-capacity FIFO used to
// keep the last N lines of subprocess output for error reporting
// (steps/step.py:1334).

#[derive(Debug)]
pub struct RingBuffer<T> {
    capacity: usize,
    data: std::collections::VecDeque<T>,
}

impl<T: Clone> RingBuffer<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            data: std::collections::VecDeque::new(),
        }
    }

    /// Push an element, evicting the oldest when at capacity.
    pub fn push(&mut self, value: T) {
        if self.data.len() == self.capacity {
            self.data.pop_front();
        }
        self.data.push_back(value);
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.data.iter()
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest() {
        let mut rb: RingBuffer<i32> = RingBuffer::new(3);
        for i in 0..5 {
            rb.push(i);
        }
        let collected: Vec<_> = rb.iter().copied().collect();
        assert_eq!(collected, vec![2, 3, 4]);
        assert_eq!(rb.len(), 3);
    }
}
