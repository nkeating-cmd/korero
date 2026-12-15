import React from "react";
import ReactDOM from "react-dom/client";
import { RecorderCompanion } from "./RecorderCompanion";
// Kōrero 1.58: the device menus are translated (English strings; no backend call).
import "../i18n";
import "../App.css";
import "../styles/kx.css";
import "../styles/appearance.css";
import { startAppearance } from "../lib/appearance";

// Kōrero 1.56: the companion follows the main window's light or dark choice.
startAppearance();

// Kōrero 1.42: the companion window (C1 on the design canvas). It owns no
// recording state — it draws what the main window broadcasts and sends
// commands back, so closing it never affects the meeting.
ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <RecorderCompanion />
  </React.StrictMode>,
);
