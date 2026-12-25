// Kōrero 1.61: the pill's sound meter, kept apart from the component so it can
// be tested, and so the pill can draw it without a React render per frame.

/** Which of the nine bars the hands-free pill shows: it has less room. */
export const HANDS_FREE_BARS = [1, 3, 4, 5, 7];

/**
 * The bar heights for one frame, as CSS scaleY from 0.12 to 1. The bars
 * breathe gently at silence and the sound rides on top, so they are never
 * flat (unchanged since v1.2.0).
 */
export const barScales = (smoothed: number[], t: number, count = 9): number[] =>
  Array.from({ length: count }, (_, i) => {
    const idle = 0.12 + 0.06 * (0.5 + 0.5 * Math.sin(t * 4.0 + i * 0.9));
    const audio = Math.min(1, Math.pow(smoothed[i] || 0, 0.7));
    return Math.max(idle, audio);
  });

/**
 * Levels now arrive at most 30 times a second. The pill used to get about 180
 * (each level was sent to it twice), so each one now counts for more, to keep
 * the bars as lively as before.
 */
export const smoothLevels = (prev: number[], next: number[]): number[] =>
  prev.map((p, i) => p * 0.45 + (next[i] || 0) * 0.55);
