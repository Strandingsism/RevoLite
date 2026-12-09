import { useEffect, useRef, useState } from "react";

export const PRESET_COLORS: Array<{ name: string; hex: string }> = [
  { name: "纯白", hex: "#FFFFFF" },
  { name: "暖白", hex: "#FFE4B5" },
  { name: "冰蓝", hex: "#00D4FF" },
  { name: "深蓝", hex: "#2563EB" },
  { name: "青绿", hex: "#00FFAA" },
  { name: "翠绿", hex: "#22C55E" },
  { name: "明黄", hex: "#FACC15" },
  { name: "活力橙", hex: "#FF7A00" },
  { name: "正红", hex: "#FF1E1E" },
  { name: "洋红", hex: "#FF2E93" },
  { name: "炫紫", hex: "#8B5CF6" },
  { name: "靛蓝", hex: "#6366F1" },
];

export function normalizeHexColor(raw: string): string | null {
  const cleaned = raw.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(cleaned)) return null;
  return `#${cleaned.toUpperCase()}`;
}

export function hexToHsv(hex: string): { h: number; s: number; v: number } {
  const norm = normalizeHexColor(hex) ?? "#FFFFFF";
  const r = parseInt(norm.slice(1, 3), 16) / 255;
  const g = parseInt(norm.slice(3, 5), 16) / 255;
  const b = parseInt(norm.slice(5, 7), 16) / 255;

  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;

  let h = 0;
  if (d !== 0) {
    if (max === r) {
      h = 60 * (((g - b) / d) % 6);
    } else if (max === g) {
      h = 60 * ((b - r) / d + 2);
    } else {
      h = 60 * ((r - g) / d + 4);
    }
  }
  if (h < 0) h += 360;
  const s = max === 0 ? 0 : d / max;
  return { h: Math.round(h), s, v: max };
}

export function hsvToHex(h: number, s: number, v: number): string {
  const hh = ((h % 360) + 360) % 360;
  const ss = Math.min(Math.max(s, 0), 1);
  const vv = Math.min(Math.max(v, 0), 1);

  const c = vv * ss;
  const x = c * (1 - Math.abs(((hh / 60) % 2) - 1));
  const m = vv - c;

  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (hh < 60) {
    [r1, g1, b1] = [c, x, 0];
  } else if (hh < 120) {
    [r1, g1, b1] = [x, c, 0];
  } else if (hh < 180) {
    [r1, g1, b1] = [0, c, x];
  } else if (hh < 240) {
    [r1, g1, b1] = [0, x, c];
  } else if (hh < 300) {
    [r1, g1, b1] = [x, 0, c];
  } else {
    [r1, g1, b1] = [c, 0, x];
  }

  const toHex = (n: number) =>
    Math.round((n + m) * 255)
      .toString(16)
      .padStart(2, "0")
      .toUpperCase();
  return `#${toHex(r1)}${toHex(g1)}${toHex(b1)}`;
}

interface ColorPickerModalProps {
  title: string;
  initialHex: string;
  hint?: string;
  onApplyColor: (hex: string) => void;
  onClose: () => void;
}

export function ColorPickerModal({
  title,
  initialHex,
  hint,
  onApplyColor,
  onClose,
}: ColorPickerModalProps) {
  const originRef = useRef(normalizeHexColor(initialHex) ?? "#FFFFFF");
  const svBoxRef = useRef<HTMLDivElement | null>(null);
  const draggingRef = useRef(false);

  const [hsv, setHsv] = useState(() => hexToHsv(originRef.current));
  const [hexInput, setHexInput] = useState(originRef.current);

  const currentHex = hsvToHex(hsv.h, hsv.s, hsv.v);

  useEffect(() => {
    setHexInput(currentHex);
  }, [currentHex]);

  const updateSvFromPointer = (
    clientX: number,
    clientY: number,
    commit: boolean
  ) => {
    const el = svBoxRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const s = Math.min(Math.max((clientX - rect.left) / rect.width, 0), 1);
    const v = Math.min(
      Math.max(1 - (clientY - rect.top) / rect.height, 0),
      1
    );
    const nextHsv = { h: hsv.h, s, v };
    setHsv(nextHsv);
    if (commit) {
      onApplyColor(hsvToHex(nextHsv.h, nextHsv.s, nextHsv.v));
    }
  };

  const handleSelectHex = (hex: string) => {
    const norm = normalizeHexColor(hex);
    if (!norm) return;
    setHsv(hexToHsv(norm));
    setHexInput(norm);
    onApplyColor(norm);
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="color-picker-title"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="modal-card cp-card">
        <div className="cp-header">
          <span id="color-picker-title" className="modal-title">
            {title}
          </span>
          <div className="cp-hex-group">
            <span
              className="cp-preview-dot"
              style={{ backgroundColor: currentHex }}
            />
            <input
              type="text"
              className="cp-hex-input"
              aria-label="十六进制颜色值"
              maxLength={7}
              value={hexInput}
              onChange={(e) => {
                const val = e.target.value.toUpperCase();
                setHexInput(val);
                const norm = normalizeHexColor(val);
                if (norm) {
                  setHsv(hexToHsv(norm));
                  onApplyColor(norm);
                }
              }}
            />
          </div>
        </div>

        {/* 2D Saturation / Brightness canvas */}
        <div
          ref={svBoxRef}
          className="cp-sv-box"
          data-testid="cp-sv-box"
          style={{ backgroundColor: `hsl(${hsv.h}, 100%, 50%)` }}
          onPointerDown={(e) => {
            draggingRef.current = true;
            if (typeof e.currentTarget.setPointerCapture === "function") {
              try {
                e.currentTarget.setPointerCapture(e.pointerId);
              } catch {
                // ignore synthetic pointer events in test environment
              }
            }
            updateSvFromPointer(e.clientX, e.clientY, true);
          }}
          onPointerMove={(e) => {
            if (!draggingRef.current) return;
            updateSvFromPointer(e.clientX, e.clientY, false);
          }}
          onPointerUp={(e) => {
            if (!draggingRef.current) return;
            draggingRef.current = false;
            updateSvFromPointer(e.clientX, e.clientY, true);
          }}
          onPointerCancel={() => {
            draggingRef.current = false;
          }}
        >
          <div className="cp-sv-white" />
          <div className="cp-sv-black" />
          <div
            className="cp-sv-thumb"
            style={{
              left: `${Math.round(hsv.s * 100)}%`,
              top: `${Math.round((1 - hsv.v) * 100)}%`,
              backgroundColor: currentHex,
            }}
          />
        </div>

        {/* Rainbow Hue slider */}
        <div className="cp-hue-row">
          <input
            type="range"
            aria-label="色相"
            className="cp-hue-slider"
            min={0}
            max={359}
            step={1}
            value={hsv.h}
            onChange={(e) => {
              const nextH = Number(e.target.value);
              const nextHsv = { h: nextH, s: Math.max(hsv.s, 0.05), v: Math.max(hsv.v, 0.1) };
              setHsv(nextHsv);
              onApplyColor(hsvToHex(nextHsv.h, nextHsv.s, nextHsv.v));
            }}
          />
        </div>

        {/* 12 curated quick swatches */}
        <div className="cp-swatches" role="group" aria-label="预设颜色">
          {PRESET_COLORS.map((preset) => {
            const active = currentHex === preset.hex;
            return (
              <button
                key={preset.hex}
                type="button"
                className={`cp-swatch-btn ${active ? "active" : ""}`}
                aria-label={`预设颜色 ${preset.name} ${preset.hex}`}
                title={`${preset.name} (${preset.hex})`}
                style={{ backgroundColor: preset.hex }}
                onClick={() => handleSelectHex(preset.hex)}
              />
            );
          })}
        </div>

        {hint && <div className="cp-hint">{hint}</div>}

        <div className="modal-actions">
          <button
            type="button"
            className="action-btn"
            onClick={() => {
              handleSelectHex(originRef.current);
              onClose();
            }}
          >
            还原
          </button>
          <button
            type="button"
            className="action-btn primary"
            onClick={onClose}
          >
            完成
          </button>
        </div>
      </div>
    </div>
  );
}
