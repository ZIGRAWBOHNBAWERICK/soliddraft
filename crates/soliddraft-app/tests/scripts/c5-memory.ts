// C5: keeps everything it makes.
const kept: string[] = [];
for (;;) {
  kept.push("x".repeat(100_000) + kept.length);
}
