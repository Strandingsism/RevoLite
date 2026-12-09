import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { OsdPayload } from "./types";
import { FanIcon, MonitorIcon, PaletteIcon, PowerIcon, RocketIcon } from "./icons";

const OSD_SHOW_EVENT = "revolite://osd-show";

function OsdIcon({ kind }: { kind: string }) {
  switch (kind) {
    case "boost":
      return <FanIcon width={18} height={18} />;
    case "display":
      return <MonitorIcon width={18} height={18} />;
    case "gamut":
      return <PaletteIcon width={18} height={18} />;
    case "power":
      return <PowerIcon width={18} height={18} />;
    default:
      return <RocketIcon width={18} height={18} />;
  }
}

export function OsdOverlay() {
  const [payload, setPayload] = useState<OsdPayload | null>(null);
  const [seq, setSeq] = useState(0);

  useEffect(() => {
    document.documentElement.classList.add("osd-root");
    document.body.classList.add("osd-root");
    let unlisten: (() => void) | null = null;
    void listen<OsdPayload>(OSD_SHOW_EVENT, (event) => {
      setPayload(event.payload);
      setSeq((n) => n + 1);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
      document.documentElement.classList.remove("osd-root");
      document.body.classList.remove("osd-root");
    };
  }, []);

  if (!payload) {
    return null;
  }

  return (
    <div className="osd-stage" aria-live="polite">
      <div
        key={seq}
        className={`osd-pill osd-accent-${payload.accent || "balance"}`}
      >
        <span className="osd-icon">
          <OsdIcon kind={payload.kind} />
        </span>
        <div className="osd-text">
          <span className="osd-title">{payload.title}</span>
          {payload.subtitle && (
            <span className="osd-sub">{payload.subtitle}</span>
          )}
        </div>
      </div>
    </div>
  );
}
