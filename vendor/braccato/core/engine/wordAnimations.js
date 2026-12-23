import { RTL_CLASS } from "../constants.js";
import { registerThemeSetting } from "../themeSettings.js";
import { correctedAnimationTimeMs, followSongClock, mirrorHighlightAnimations, seekAnimation } from "./animationTiming.js";
import { GECKO_REDRAW, GECKO_REDRAW_KEYFRAMES, GECKO_REDRAW_PERIOD_MS, LETTER_WAVE_CREST_OFFSET, planLetterWave, swipeRamp, } from "./letterPlans.js";
import { resetPartAnimations } from "./lineAnimationState.js";
import { planCellSweep } from "./sweepPlans.js";
import { acquireWaveAnimation } from "./wavePool.js";
const SWIPE_LEAD_RATIO = registerThemeSetting("blyrics-swipe-lead-ratio", 0.1);
const SWIPE_DURATION_RATIO = registerThemeSetting("blyrics-swipe-duration-ratio", 1.6);
const LINE_SYNCED_WORD_CLASS = "blyrics-line-synced-word";
const INSTANT_MS = 1;
// The sweep holds a word's reveal in its own layers, so the word's own opacity is all that animates on it.
const SHOWN = [{ opacity: 1 }, { opacity: 1 }];
const FADE_IN = [{ opacity: 0 }, { opacity: 1 }];
export function startWordAnimations(engine, part, config, lyricTimeS, appliedTimingOffsetMs) {
    resetPartAnimations(part);
    const word = wordTimeline(engine, part, config, lyricTimeS, appliedTimingOffsetMs);
    const highlight = part.lyricElement.classList.contains(LINE_SYNCED_WORD_CLASS)
        ? lineSyncedHighlight(word)
        : richSyncedHighlight(word);
    const motion = config.enabled.wordWobble ? [...wobble(word), ...letterWave(word)] : [];
    part.animations = [...highlight, ...mirrorHighlightAnimations(part, highlight), ...motion];
}
export function startWordExitAnimation(part, config) {
    resetPartAnimations(part);
    const fades = config.enabled.highlightFade;
    const durationMs = fades ? config.highlight.fadeOutDurationMs : INSTANT_MS;
    const glowRest = glowShows(part, config) ? { filter: config.highlight.glowTo } : {};
    const fadeOut = part.highlightElement.animate([
        { opacity: 1, ...glowRest },
        { opacity: 0, ...glowRest },
    ], {
        duration: durationMs,
        easing: fades ? config.highlight.fadeOutEasing : "linear",
        fill: "none",
    });
    part.animations = [fadeOut, ...mirrorHighlightAnimations(part, [fadeOut])];
    fadeOut.addEventListener("finish", () => resetPartAnimations(part), { once: true });
}
function wordTimeline(engine, part, config, lyricTimeS, appliedTimingOffsetMs) {
    const durationMs = Math.max(0, part.duration * 1000);
    return {
        engine,
        part,
        config,
        appliedTimingOffsetMs,
        elapsedMs: (lyricTimeS - part.time) * 1000,
        durationMs,
        swipeLeadMs: durationMs * SWIPE_LEAD_RATIO.getNumberValue(),
        swipeDurationMs: durationMs * SWIPE_DURATION_RATIO.getNumberValue(),
        glowDurationMs: Math.max(durationMs * config.highlight.glowDurationRatio, config.highlight.glowMinDurationMs),
    };
}
function scheduledTimeMs(word, elapsedMs, durationMs) {
    return correctedAnimationTimeMs(elapsedMs, word.appliedTimingOffsetMs, durationMs);
}
function followSong(word, animation, currentTimeMs, { offsetMs = 0, skipDriftSample = false } = {}) {
    const { appliedTimingOffsetMs } = word;
    followSongClock(word.engine, animation, { appliedTimingOffsetMs, offsetMs, skipDriftSample });
    seekAnimation(word.engine, animation, currentTimeMs);
    return animation;
}
function glowShows(part, config) {
    return config.enabled.highlightGlow && !part.glowSuppressed;
}
function richSyncedHighlight(word) {
    const { part, config } = word;
    const animations = config.enabled.highlightSwipe ? swipe(word) : [];
    const show = part.highlightElement.animate(SHOWN, { duration: INSTANT_MS, easing: "linear", fill: "forwards" });
    animations.push(followSong(word, show, scheduledTimeMs(word, word.elapsedMs, INSTANT_MS)));
    if (glowShows(part, config))
        animations.push(glow(word, word.glowDurationMs));
    return animations;
}
function lineSyncedHighlight(word) {
    const { part, config } = word;
    const fades = config.enabled.highlightFade;
    const durationMs = fades ? config.highlight.fadeInDurationMs : INSTANT_MS;
    const fadeIn = part.highlightElement.animate(FADE_IN, {
        duration: durationMs,
        easing: fades ? config.highlight.fadeInEasing : "linear",
        fill: "forwards",
    });
    const animations = [followSong(word, fadeIn, scheduledTimeMs(word, word.elapsedMs, durationMs))];
    if (glowShows(part, config))
        animations.push(glow(word, config.highlight.glowMinDurationMs));
    return animations;
}
function swipe(word) {
    const { part, swipeLeadMs, swipeDurationMs } = word;
    const currentTimeMs = scheduledTimeMs(word, word.elapsedMs + swipeLeadMs, swipeDurationMs);
    return part.sweep ? compositedSwipe(word, part.sweep, currentTimeMs) : [];
}
/**
 * Slides each cell's mask from where the swipe begins back to its resting place and its text the other
 * way. Filled backwards because the resting pose is the lit one. Only the first mask's animation feeds
 * the drift check; the others carry the same timing and would repeat it.
 */
function compositedSwipe(word, cells, currentTimeMs) {
    const { part, config, swipeLeadMs, swipeDurationMs } = word;
    const rtl = part.highlightElement.classList.contains(RTL_CLASS);
    const timing = {
        duration: swipeDurationMs,
        easing: config.highlight.swipeEasing,
        fill: "both",
    };
    const animations = [];
    cells.forEach((cell, index) => {
        const span = cell.span ?? { start: index / cells.length, width: 1 / cells.length };
        const plan = planCellSweep(swipeRamp(config), span, rtl);
        if (!plan)
            return;
        for (const [element, keyframes] of [
            [cell.mask, plan.mask],
            [cell.text, plan.text],
        ]) {
            const slide = element.animate(keyframes, timing);
            animations.push(followSong(word, slide, currentTimeMs, { offsetMs: swipeLeadMs, skipDriftSample: animations.length > 0 }));
        }
    });
    return animations;
}
function glow(word, durationMs) {
    const { part, config } = word;
    const keyframes = [{ filter: config.highlight.glowFrom }, { filter: config.highlight.glowTo }];
    const shrink = part.highlightElement.animate(keyframes, {
        duration: durationMs,
        easing: config.highlight.glowEasing,
        fill: config.highlight.glowRestingInvisible ? "none" : "forwards",
    });
    return followSong(word, shrink, scheduledTimeMs(word, word.elapsedMs, durationMs), { skipDriftSample: true });
}
function wobble(word) {
    const { wobbleFrom, wobblePeak, wobblePeakOffset, wobblePeakEasing, wobbleSettle, wobbleSettleOffset } = word.config.word;
    const { wobbleTo, wobbleEndEasing, wobbleDurationMs, wobbleEasing } = word.config.word;
    const keyframes = [
        { transform: wobbleFrom },
        { transform: wobblePeak, offset: wobblePeakOffset, easing: wobblePeakEasing },
        { transform: wobbleSettle, offset: Math.max(wobblePeakOffset, wobbleSettleOffset) },
        { transform: wobbleTo, easing: wobbleEndEasing },
    ];
    const timing = { duration: wobbleDurationMs, easing: wobbleEasing, fill: "forwards" };
    const currentTimeMs = scheduledTimeMs(word, word.elapsedMs, wobbleDurationMs);
    return word.part.wobbleElements.map(element => followSong(word, element.animate(keyframes, timing), currentTimeMs));
}
function letterWave(word) {
    const { part } = word;
    const letterCount = part.letterElements?.length ?? 0;
    if (letterCount === 0)
        return [];
    const run = planLetterWaveRun(word, letterCount);
    const animations = [];
    floatLetters(word, run, part.letterElements, true, animations);
    floatLetters(word, run, part.highlightLetterElements, false, animations);
    return animations;
}
function planLetterWaveRun(word, letterCount) {
    const { config } = word;
    const emphasise = word.part.lyricElement.dataset.longWord === "true";
    const emphasisPeak = emphasise ? ` scale(${config.letterWave.emphasisScale})` : "";
    const emphasisRest = emphasise ? " scale(1)" : "";
    const keyframes = [
        { transform: `translateY(0)${emphasisRest}`, easing: config.letterWave.riseEasing },
        {
            transform: `${config.letterWave.transform}${emphasisPeak}`,
            offset: LETTER_WAVE_CREST_OFFSET,
            easing: config.letterWave.fallEasing,
        },
        { transform: `${config.letterWave.settle}${emphasisRest}` },
    ];
    const waves = planLetterWave(swipeRamp(config), letterCount, word.durationMs, word.swipeDurationMs, word.swipeLeadMs, config.letterWave.durationMs);
    // Carry early starts in the clock offset; negative delays make finished waves appear late to drift sampling.
    const headStartMs = Math.max(0, -Math.min(...waves.map(wave => wave.delayMs)));
    const waveEndsMs = waves.map(wave => wave.delayMs + wave.durationMs);
    const lastWaveEndMs = Math.max(...waveEndsMs);
    return {
        waves,
        keyframes,
        signature: JSON.stringify(keyframes),
        headStartMs,
        lastEndingWaveIndex: waveEndsMs.lastIndexOf(lastWaveEndMs),
        startAtMs: scheduledTimeMs(word, word.elapsedMs + headStartMs, headStartMs + lastWaveEndMs),
    };
}
function floatLetters(word, run, letters, isBaseText, animations) {
    letters?.forEach((letterElement, index) => {
        const wave = run.waves[index];
        const delayMs = wave.delayMs + run.headStartMs;
        const float = acquireWaveAnimation(word.engine, letterElement, run.keyframes, run.signature, {
            duration: wave.durationMs,
            delay: delayMs,
            fill: "forwards",
        });
        const skipDriftSample = !isBaseText || index !== run.lastEndingWaveIndex;
        animations.push(followSong(word, float, run.startAtMs, { offsetMs: run.headStartMs, skipDriftSample }));
        if (!GECKO_REDRAW || !isBaseText)
            return;
        const redraw = letterElement.animate(GECKO_REDRAW_KEYFRAMES, {
            duration: GECKO_REDRAW_PERIOD_MS,
            iterations: wave.durationMs / GECKO_REDRAW_PERIOD_MS,
            delay: delayMs,
            composite: "add",
        });
        animations.push(followSong(word, redraw, run.startAtMs, { offsetMs: run.headStartMs, skipDriftSample: true }));
    });
}
