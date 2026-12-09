import { useId, useRef, useState } from "react";
import type { FanCurvePoint } from "./types";

const SVG_W = 364;
const SVG_H = 172;
const PAD_L = 34;
const PAD_R = 14;
const PAD_T = 14;
const PAD_B = 24;
const PLOT_W = SVG_W - PAD_L - PAD_R;
const PLOT_H = SVG_H - PAD_T - PAD_B;
const TEMP_MIN = 30;
const TEMP_MAX = 100;

export function highTempMinDutyPct(tempC: number): number {
  if (tempC >= 100) return 80;
  if (tempC >= 90) return 60;
  return 0;
}

/**
 * Updates a single node in an 8-point fan curve while maintaining:
 * - clamped 0..100% bounds
 * - verified high-temp safety floor (90°C >= 60%, 100°C >= 80%)
 * - monotonic non-decreasing order across all nodes
 */
export function updateCurvePoint(
  points: FanCurvePoint[],
  index: number,
  rawDutyPct: number
): FanCurvePoint[] {
  if (index < 0 || index >= points.length) return points;
  const next = points.map((p) => ({ ...p }));
  const floor = highTempMinDutyPct(next[index].temp_c);
  const clamped = Math.max(floor, Math.min(100, Math.round(rawDutyPct)));
  next[index].duty_pct = clamped;

  // Push subsequent points up so curve stays non-decreasing.
  for (let i = index + 1; i < next.length; i += 1) {
    const f = highTempMinDutyPct(next[i].temp_c);
    if (next[i].duty_pct < next[i - 1].duty_pct) {
      next[i].duty_pct = Math.max(f, next[i - 1].duty_pct);
    }
  }

  // Pull earlier points down if they exceed the dragged point.
  for (let i = index - 1; i >= 0; i -= 1) {
    const f = highTempMinDutyPct(next[i].temp_c);
    if (next[i].duty_pct > next[i + 1].duty_pct) {
      next[i].duty_pct = Math.max(f, next[i + 1].duty_pct);
    }
  }

  // Final monotonic forward pass ensuring high-temp floors are never violated.
  let running = 0;
  for (let i = 0; i < next.length; i += 1) {
    const f = highTempMinDutyPct(next[i].temp_c);
    next[i].duty_pct = Math.max(running, Math.max(f, Math.min(100, next[i].duty_pct)));
    running = next[i].duty_pct;
  }

  return next;
}

function xForTemp(tempC: number): number {
  const clamped = Math.max(TEMP_MIN, Math.min(TEMP_MAX, tempC));
  return PAD_L + ((clamped - TEMP_MIN) / (TEMP_MAX - TEMP_MIN)) * PLOT_W;
}

function yForDuty(dutyPct: number): number {
  const clamped = Math.max(0, Math.min(100, dutyPct));
  return PAD_T + ((100 - clamped) / 100) * PLOT_H;
}

function interpolateDuty(points: FanCurvePoint[], tempC: number): number {
  if (points.length === 0) return 0;
  if (tempC <= points[0].temp_c) return points[0].duty_pct;
  const last = points[points.length - 1];
  if (tempC >= last.temp_c) return last.duty_pct;
  for (let i = 0; i < points.length - 1; i += 1) {
    const a = points[i];
    const b = points[i + 1];
    if (tempC >= a.temp_c && tempC <= b.temp_c) {
      const span = b.temp_c - a.temp_c;
      const ratio = span > 0 ? (tempC - a.temp_c) / span : 0;
      return a.duty_pct + ratio * (b.duty_pct - a.duty_pct);
    }
  }
  return last.duty_pct;
}

interface FanCurveChartProps {
  channelLabel: string;
  accentColor: string;
  points: FanCurvePoint[];
  disabled: boolean;
  liveTempC: number | null;
  liveRpm: number | null;
  onChange: (next: FanCurvePoint[]) => void;
}

export function FanCurveChart({
  channelLabel,
  accentColor,
  points,
  disabled,
  liveTempC,
  liveRpm,
  onChange,
}: FanCurveChartProps) {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const gradientId = useId();
  const [activeIdx, setActiveIdx] = useState<number | null>(null);

  const clientYToDuty = (clientY: number): number => {
    const svg = svgRef.current;
    if (!svg) return 0;
    const rect = svg.getBoundingClientRect();
    if (rect.height <= 0) return 0;
    const svgY = ((clientY - rect.top) / rect.height) * SVG_H;
    const ratio = 1 - (svgY - PAD_T) / PLOT_H;
    return Math.max(0, Math.min(100, Math.round(ratio * 100)));
  };

  const handlePointerDown = (
    idx: number,
    e: React.PointerEvent<SVGCircleElement>
  ) => {
    if (disabled) return;
    e.preventDefault();
    setActiveIdx(idx);
    if (typeof e.currentTarget.setPointerCapture === "function") {
      try {
        e.currentTarget.setPointerCapture(e.pointerId);
      } catch {
        // Ignore capture errors in synthetic test environments.
      }
    }
    onChange(updateCurvePoint(points, idx, clientYToDuty(e.clientY)));
  };

  const handlePointerMove = (
    idx: number,
    e: React.PointerEvent<SVGCircleElement>
  ) => {
    if (disabled || activeIdx !== idx) return;
    e.preventDefault();
    onChange(updateCurvePoint(points, idx, clientYToDuty(e.clientY)));
  };

  const handlePointerUp = (e: React.PointerEvent<SVGCircleElement>) => {
    if (activeIdx === null) return;
    if (typeof e.currentTarget.releasePointerCapture === "function") {
      try {
        e.currentTarget.releasePointerCapture(e.pointerId);
      } catch {
        // Ignore release errors.
      }
    }
    setActiveIdx(null);
  };

  const handleKeyDown = (idx: number, e: React.KeyboardEvent<SVGCircleElement>) => {
    if (disabled) return;
    const step = e.shiftKey ? 1 : 5;
    if (e.key === "ArrowUp" || e.key === "ArrowRight") {
      e.preventDefault();
      onChange(updateCurvePoint(points, idx, points[idx].duty_pct + step));
    } else if (e.key === "ArrowDown" || e.key === "ArrowLeft") {
      e.preventDefault();
      onChange(updateCurvePoint(points, idx, points[idx].duty_pct - step));
    }
  };

  const coords = points.map((p) => ({
    x: xForTemp(p.temp_c),
    y: yForDuty(p.duty_pct),
    point: p,
  }));

  const polylineStr = coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ");
  const baselineY = yForDuty(0);
  const areaPath =
    coords.length > 0
      ? `M ${coords[0].x.toFixed(1)} ${baselineY.toFixed(1)} ` +
        coords.map((c) => `L ${c.x.toFixed(1)} ${c.y.toFixed(1)}`).join(" ") +
        ` L ${coords[coords.length - 1].x.toFixed(1)} ${baselineY.toFixed(1)} Z`
      : "";

  // Visual floor guard area for 90°C >= 60% and 100°C >= 80%
  const x90 = xForTemp(90);
  const x100 = xForTemp(100);
  const y60 = yForDuty(60);
  const y80 = yForDuty(80);
  const floorGuardPath = `M ${x90.toFixed(1)} ${baselineY.toFixed(1)} L ${x90.toFixed(1)} ${y60.toFixed(1)} L ${x100.toFixed(1)} ${y80.toFixed(1)} L ${x100.toFixed(1)} ${baselineY.toFixed(1)} Z`;

  const hasLiveTemp = liveTempC !== null && liveTempC >= 20 && liveTempC <= 110;
  const liveX = hasLiveTemp ? xForTemp(liveTempC) : 0;
  const liveY = hasLiveTemp ? yForDuty(interpolateDuty(points, liveTempC)) : 0;

  const activePoint = activeIdx !== null ? points[activeIdx] : null;
  const liveText = [
    liveTempC !== null ? `${liveTempC}°C` : null,
    liveRpm !== null ? `${liveRpm} RPM` : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className={`curve-card ${disabled ? "disabled" : ""}`}>
      <div className="curve-header">
        <span className="curve-title">{channelLabel} 风扇曲线</span>
        <span className="curve-meta">
          {activePoint
            ? `调节中: ${activePoint.temp_c}°C → ${activePoint.duty_pct}%`
            : liveText || "拖动节点调节转速"}
        </span>
      </div>

      <div className="curve-canvas-wrap">
        <svg
          ref={svgRef}
          className="curve-svg"
          viewBox={`0 0 ${SVG_W} ${SVG_H}`}
          role="img"
          aria-label={`${channelLabel} 风扇转速曲线`}
        >
          <defs>
            <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor={accentColor} stopOpacity="0.26" />
              <stop offset="100%" stopColor={accentColor} stopOpacity="0.02" />
            </linearGradient>
          </defs>

          {/* Horizontal grid lines */}
          {[0, 25, 50, 75, 100].map((pct) => {
            const y = yForDuty(pct);
            return (
              <g key={`y-${pct}`}>
                <line
                  x1={PAD_L}
                  y1={y}
                  x2={SVG_W - PAD_R}
                  y2={y}
                  className="curve-grid-line"
                />
                {pct % 50 === 0 && (
                  <text
                    x={PAD_L - 6}
                    y={y + 3.5}
                    textAnchor="end"
                    className="curve-axis-label"
                  >
                    {pct}%
                  </text>
                )}
              </g>
            );
          })}

          {/* Vertical grid lines */}
          {points.map((p) => {
            const x = xForTemp(p.temp_c);
            return (
              <g key={`x-${p.temp_c}`}>
                <line
                  x1={x}
                  y1={PAD_T}
                  x2={x}
                  y2={baselineY}
                  className="curve-grid-line"
                />
                <text
                  x={x}
                  y={SVG_H - 7}
                  textAnchor="middle"
                  className="curve-axis-label"
                >
                  {p.temp_c}°
                </text>
              </g>
            );
          })}

          {/* High-temp hardware safety floor zone (90°C >= 60%, 100°C >= 80%) */}
          <path d={floorGuardPath} className="curve-safety-zone" />

          {/* Area fill & curve line */}
          {areaPath && <path d={areaPath} fill={`url(#${gradientId})`} />}
          {polylineStr && (
            <polyline
              points={polylineStr}
              fill="none"
              stroke={accentColor}
              strokeWidth="2.2"
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          )}

          {/* Live sensor temp marker */}
          {hasLiveTemp && (
            <g className="curve-live-marker">
              <line
                x1={liveX}
                y1={PAD_T}
                x2={liveX}
                y2={baselineY}
                stroke={accentColor}
                strokeWidth="1"
                strokeDasharray="3 3"
                opacity="0.65"
              />
              <circle
                cx={liveX}
                cy={liveY}
                r="3.2"
                fill={accentColor}
                opacity="0.85"
              />
            </g>
          )}

          {/* Draggable 8-point nodes */}
          {coords.map(({ x, y, point }, idx) => {
            const isDragging = activeIdx === idx;
            const floor = highTempMinDutyPct(point.temp_c);
            return (
              <g key={point.temp_c}>
                <circle
                  cx={x}
                  cy={y}
                  r={isDragging ? 6.5 : 4.8}
                  fill="var(--surface)"
                  stroke={accentColor}
                  strokeWidth={isDragging ? 2.5 : 2}
                  className="curve-node-visual"
                />
                <circle
                  cx={x}
                  cy={y}
                  r="13"
                  fill="transparent"
                  className={disabled ? "curve-node-hit disabled" : "curve-node-hit"}
                  role="slider"
                  tabIndex={disabled ? -1 : 0}
                  aria-label={`${channelLabel} ${point.temp_c}°C 风扇转速`}
                  aria-valuemin={floor}
                  aria-valuemax={100}
                  aria-valuenow={point.duty_pct}
                  aria-disabled={disabled}
                  onPointerDown={(e) => handlePointerDown(idx, e)}
                  onPointerMove={(e) => handlePointerMove(idx, e)}
                  onPointerUp={handlePointerUp}
                  onPointerCancel={handlePointerUp}
                  onKeyDown={(e) => handleKeyDown(idx, e)}
                />
              </g>
            );
          })}
        </svg>

        {disabled && (
          <div className="curve-disabled-overlay">
            未启用自定义风扇曲线 · 仅应用功耗上限
          </div>
        )}
      </div>

      <div className="curve-hint">
        高温安全底线：90°C ≥ 60%，100°C ≥ 80%（自动保持单调递增）
      </div>
    </div>
  );
}
