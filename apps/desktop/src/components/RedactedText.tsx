/** Text drawn as neutral bars of the same shape, for screen sharing. Shows at
 *  most `words` bars. */
export function RedactedText({ text, words }: { text: string; words: number }) {
  return (
    <span role="img" aria-label="Text hidden" className="select-none">
      {text
        .split(/\s+/)
        .filter(Boolean)
        .slice(0, words)
        .map((word, i) => (
          <span
            key={i}
            aria-hidden
            className="mr-[0.3em] inline-block h-[0.55em] rounded-[2px] bg-muted-foreground/25 align-middle"
            style={{ width: `${Math.min(word.length, 14) * 0.5}em` }}
          />
        ))}
    </span>
  );
}
