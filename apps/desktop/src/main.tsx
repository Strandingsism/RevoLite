import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { OsdOverlay } from "./OsdOverlay";
import "./styles.css";

const isOsdWindow =
  new URLSearchParams(window.location.search).get("window") === "osd";

const rootClass = isOsdWindow ? "osd-root" : "main-root";
document.documentElement.classList.add(rootClass);
document.body.classList.add(rootClass);

createRoot(document.getElementById("root")!).render(
  <StrictMode>{isOsdWindow ? <OsdOverlay /> : <App />}</StrictMode>
);
