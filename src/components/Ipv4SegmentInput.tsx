import { useRef } from 'react';

interface Props {
  value: [string, string, string, string];
  onChange: (next: [string, string, string, string]) => void;
  onPrefixPaste?: (prefix: number) => void;
  onEnter?: () => void;
  placeholders?: [string, string, string, string];
}

/**
 * Ergonomic 4-segment IPv4 input:
 * - Digits only (0..=255), auto-advances on `.` or 3 digits
 * - Backspace on empty segment moves back to previous box
 * - Paste full IPv4 (`172.16.1.10`) or CIDR (`172.16.0.0/16`) into any box
 */
export function Ipv4SegmentInput({
  value,
  onChange,
  onPrefixPaste,
  onEnter,
  placeholders = ['172', '16', '0', '1'],
}: Props) {
  const refs = useRef<(HTMLInputElement | null)[]>([null, null, null, null]);

  const setSegment = (idx: number, raw: string) => {
    const digits = raw.replace(/\D/g, '').slice(0, 3);
    if (digits !== '' && Number(digits) > 255) {
      return;
    }
    const next: [string, string, string, string] = [...value];
    next[idx] = digits;
    onChange(next);
    if (digits.length === 3 && idx < 3) {
      refs.current[idx + 1]?.focus();
      refs.current[idx + 1]?.select();
    }
  };

  const handleKeyDown = (idx: number, e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === '.' || e.key === '。' || e.key === 'Tab' && !e.shiftKey && idx < 3) {
      if (e.key !== 'Tab') {
        e.preventDefault();
        if (idx < 3) {
          refs.current[idx + 1]?.focus();
          refs.current[idx + 1]?.select();
        }
      }
      return;
    }
    if (e.key === 'Backspace' && value[idx] === '' && idx > 0) {
      e.preventDefault();
      refs.current[idx - 1]?.focus();
      return;
    }
    if (e.key === 'ArrowLeft' && e.currentTarget.selectionStart === 0 && idx > 0) {
      refs.current[idx - 1]?.focus();
      return;
    }
    if (
      e.key === 'ArrowRight' &&
      e.currentTarget.selectionStart === value[idx].length &&
      idx < 3
    ) {
      refs.current[idx + 1]?.focus();
      return;
    }
    if (e.key === 'Enter' && onEnter) {
      e.preventDefault();
      onEnter();
    }
  };

  const handlePaste = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const text = e.clipboardData.getData('text').trim();
    const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?:\/(\d{1,2}))?$/.exec(text);
    if (!match) return;
    e.preventDefault();
    const octs = [match[1], match[2], match[3], match[4]].map((s) => String(Math.min(255, Number(s)))) as [
      string,
      string,
      string,
      string,
    ];
    onChange(octs);
    if (match[5] && onPrefixPaste) {
      const p = Number(match[5]);
      if (p >= 1 && p <= 32) onPrefixPaste(p);
    }
    refs.current[3]?.focus();
  };

  return (
    <div className="inline-flex items-center rounded-xl border border-slate-200 bg-white px-2 py-1 focus-within:border-blue-500 focus-within:ring-1 focus-within:ring-blue-500 dark:border-slate-700 dark:bg-slate-800">
      {[0, 1, 2, 3].map((idx) => (
        <div key={idx} className="inline-flex items-center">
          <input
            ref={(el) => {
              refs.current[idx] = el;
            }}
            type="text"
            inputMode="numeric"
            value={value[idx]}
            placeholder={placeholders[idx]}
            onChange={(e) => setSegment(idx, e.target.value)}
            onKeyDown={(e) => handleKeyDown(idx, e)}
            onPaste={handlePaste}
            onFocus={(e) => e.currentTarget.select()}
            className="w-10 bg-transparent py-1 text-center font-mono text-xs outline-none placeholder:text-slate-300 dark:placeholder:text-slate-600"
          />
          {idx < 3 && <span className="select-none font-mono text-xs font-bold text-slate-400">.</span>}
        </div>
      ))}
    </div>
  );
}
