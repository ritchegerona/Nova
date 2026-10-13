let ctx: AudioContext | null = null;

/** A soft two-note "done" chime, synthesized (no audio asset to ship). */
export function playDoneChime() {
  try {
    ctx ??= new AudioContext();
    void ctx.resume(); // browsers start it suspended until a user gesture
    const t = ctx.currentTime;
    [880, 1320].forEach((freq, i) => {
      const osc = ctx!.createOscillator();
      const gain = ctx!.createGain();
      const start = t + i * 0.12;
      osc.type = 'sine';
      osc.frequency.value = freq;
      gain.gain.setValueAtTime(0.0001, start);
      gain.gain.exponentialRampToValueAtTime(0.18, start + 0.02);
      gain.gain.exponentialRampToValueAtTime(0.0001, start + 0.35);
      osc.connect(gain).connect(ctx!.destination);
      osc.start(start);
      osc.stop(start + 0.4);
    });
  } catch {
    // No audio device or API: the chime is a nicety, never an error.
  }
}
