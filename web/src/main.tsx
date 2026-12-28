import { createRoot } from "react-dom/client";
import { RouterProvider } from "react-router/dom";
import { router } from "./app/router";
import { StepUpHost } from "./features/sign-in/StepUpHost";
import { UiAppearanceProvider } from "./shared/ui/UiAppearanceProvider";

const root = document.getElementById("root");
if (!root) {
  throw new Error("Missing oodhive mount point");
}

createRoot(root).render(
  <UiAppearanceProvider>
    <RouterProvider router={router} />
    <StepUpHost />
  </UiAppearanceProvider>,
);
