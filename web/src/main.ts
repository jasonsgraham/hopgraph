import logoUrl from "../../assets/logo-mark.svg";
import "./style.css";

/** Placeholder shell until the explorer is built in M6 (architecture §7.2). */
function render(root: HTMLElement): void {
  root.innerHTML = `
    <main class="shell">
      <img class="logo" src="${logoUrl}" alt="HopGraph" width="96" height="96" />
      <h1>HopGraph Explorer</h1>
      <p>The web explorer arrives in milestone M6. This page is the M0-04 skeleton: it proves the
      bundle builds and fits the asset budget.</p>
    </main>
  `;
}

const root = document.querySelector<HTMLElement>("#app");
if (!root) {
  throw new Error("HopGraph Explorer: #app element not found");
}
render(root);
