import { createRoot } from "react-dom/client";
import { RouterProvider } from "react-router/dom";
import { router } from "./app/router";
import { UiAppearanceProvider } from "./shared/ui/UiAppearanceProvider";

const root = document.getElementById("root");
if (!root) {
  throw new Error("Missing AIForAll mount point");
}

createRoot(root).render(
  <UiAppearanceProvider>
    <RouterProvider router={router} />
  </UiAppearanceProvider>,
);
