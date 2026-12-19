export function resolveWindow(label: string): "main" | "overlay-voice" | "overlay-lyrics" | undefined {
  switch (label) {
    case "main":
    case "overlay-voice":
    case "overlay-lyrics":
      return label;
    default:
      return undefined;
  }
}
