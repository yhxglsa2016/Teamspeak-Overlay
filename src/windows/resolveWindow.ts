export function resolveWindow(label: string): "main" | "overlay-voice" | undefined {
  switch (label) {
    case "main":
    case "overlay-voice":
      return label;
    default:
      return undefined;
  }
}
