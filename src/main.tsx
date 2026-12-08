import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";

// Pas de menu contextuel de page web, sauf dans les champs de saisie (copier/coller).
document.addEventListener("contextmenu", (event) => {
  const target = event.target;
  if (target instanceof HTMLElement && target.closest("input, textarea")) return;
  event.preventDefault();
});

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
