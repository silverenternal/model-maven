/**
 * Tone.js Procedural Acoustic Feedback Engine
 * - Unlocks cleanly on Penrose Welcome [Enter] user gesture
 * - Zero external audio assets (100% pure WebAudio synthesis, offline single-binary safe)
 * - Scales envelope durations with CLI WorkbenchStyle: Default (220ms), Compact (140ms), Story (320ms)
 */

import * as Tone from 'tone';
import type { WorkbenchStyle } from '../i18n';
import type { AlignmentKind } from './sliceScene';

class ModelMavenSoundEngine {
  private enabled: boolean;
  private unlocked = false;
  private style: WorkbenchStyle = 'default';
  private poly: Tone.PolySynth | null = null;
  private membrane: Tone.MembraneSynth | null = null;
  private clickSynth: Tone.NoiseSynth | null = null;

  constructor() {
    const saved = localStorage.getItem('mm_sound');
    this.enabled = saved === 'on';
  }

  public isEnabled(): boolean {
    return this.enabled;
  }

  public setStyle(style: WorkbenchStyle): void {
    this.style = style;
  }

  private durationScale(): number {
    if (this.style === 'compact') return 0.65;
    if (this.style === 'story') return 1.38;
    return 1.0;
  }

  private ensureSynths(): void {
    if (this.poly) return;
    const gain = new Tone.Gain(0.16).toDestination();
    this.poly = new Tone.PolySynth(Tone.Synth, {
      oscillator: { type: 'triangle' },
      envelope: { attack: 0.008, decay: 0.16, sustain: 0.04, release: 0.24 },
    }).connect(gain);

    this.membrane = new Tone.MembraneSynth({
      pitchDecay: 0.03,
      octaves: 3,
      envelope: { attack: 0.002, decay: 0.14, sustain: 0.0, release: 0.12 },
    }).connect(new Tone.Gain(0.14).toDestination());

    const filter = new Tone.Filter(2400, 'bandpass').connect(new Tone.Gain(0.08).toDestination());
    this.clickSynth = new Tone.NoiseSynth({
      noise: { type: 'pink' },
      envelope: { attack: 0.001, decay: 0.028, sustain: 0 },
    }).connect(filter);
  }

  public async unlockAndEnable(turnOn = true): Promise<boolean> {
    try {
      await Tone.start();
      this.unlocked = true;
      if (turnOn) {
        this.enabled = true;
        localStorage.setItem('mm_sound', 'on');
      }
      this.ensureSynths();
      return true;
    } catch {
      return false;
    }
  }

  public async toggle(): Promise<boolean> {
    if (!this.enabled) {
      await this.unlockAndEnable(true);
      this.playFocusSlice(1024);
      return true;
    }
    this.enabled = false;
    localStorage.setItem('mm_sound', 'off');
    return false;
  }

  /**
   * Warm open fifth harmonic swell when crossing the Penrose Welcome Gate
   */
  public playWelcomeEnter(): void {
    if (!this.enabled || !this.unlocked) return;
    this.ensureSynths();
    const now = Tone.now();
    const s = this.durationScale();
    this.poly?.triggerAttackRelease(['D4', 'A4', 'F#5'], 0.22 * s, now, 0.55);
  }

  /**
   * Pitch-mapped crystalline harmonic based on operator parameter mass
   * Lightweight activation = crisp high harmonic; heavy Linear/Transformer = grounded lower octave
   */
  public playFocusSlice(paramCount: number): void {
    if (!this.enabled || !this.unlocked) return;
    this.ensureSynths();
    const notes = ['E5', 'C#5', 'A4', 'F#4', 'D4', 'B3'];
    const idx =
      paramCount <= 0
        ? 0
        : Math.min(notes.length - 1, Math.floor(Math.log10(Math.max(10, paramCount))));
    this.poly?.triggerAttackRelease(notes[idx], 0.09 * this.durationScale(), Tone.now(), 0.45);
  }

  /**
   * Wire alignment acoustic cue:
   * - match/features: consonant major third dyad
   * - mismatch (e.g. 48 != 32): dissonant minor-second + low pulse warning
   */
  public playWireAlignment(alignment: AlignmentKind): void {
    if (!this.enabled || !this.unlocked) return;
    this.ensureSynths();
    const now = Tone.now();
    const s = this.durationScale();
    if (alignment === 'mismatch') {
      this.membrane?.triggerAttackRelease('F2', 0.16 * s, now, 0.7);
      this.poly?.triggerAttackRelease(['E3', 'F3'], 0.18 * s, now + 0.02, 0.5);
    } else if (alignment === 'match' || alignment === 'features') {
      this.poly?.triggerAttackRelease(['A4', 'C#5'], 0.11 * s, now, 0.42);
    } else {
      this.poly?.triggerAttackRelease('E4', 0.08 * s, now, 0.3);
    }
  }

  /**
   * Staggered mechanical ratchet clicks when Anatomy exploded view separates or reassembles
   */
  public playAnatomyRatchet(opening: boolean): void {
    if (!this.enabled || !this.unlocked) return;
    this.ensureSynths();
    const now = Tone.now();
    for (let i = 0; i < 3; i++) {
      this.clickSynth?.triggerAttackRelease(0.02, now + i * 0.035);
    }
    this.poly?.triggerAttackRelease(opening ? 'B4' : 'E4', 0.07, now + 0.07, 0.28);
  }

  /**
   * Milestone chime for Probe / Training completion or error
   */
  public playActionStatus(ok: boolean): void {
    if (!this.enabled || !this.unlocked) return;
    this.ensureSynths();
    const now = Tone.now();
    if (ok) {
      this.poly?.triggerAttackRelease(['E4', 'B4', 'E5'], 0.16 * this.durationScale(), now, 0.42);
    } else {
      this.membrane?.triggerAttackRelease('D2', 0.2, now, 0.65);
    }
  }
}

export const soundEngine = new ModelMavenSoundEngine();
