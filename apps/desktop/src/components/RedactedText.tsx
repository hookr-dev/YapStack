/** Text drawn as neutral bars of the same shape, for screen sharing. Shows at
 *  most `words` bars. `barClassName` recolours the bars for dark surfaces. */
export function RedactedText({
  text,
  words,
  barClassName = "bg-muted-foreground/25",
}: {
  text: string;
  words: number;
  barClassName?: string;
}) {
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
            className={`mr-[0.3em] inline-block h-[0.55em] rounded-[2px] align-middle ${barClassName}`}
            style={{ width: `${Math.min(word.length, 14) * 0.5}em` }}
          />
        ))}
    </span>
  );
}
