
import { Channel, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { VoiceSnapshot } from "../../../types/voice";
import type { VoiceTransport } from "./voiceSync";

export const tauriVoiceTransport: VoiceTransport = {
  listen(name, handler) {
    return getCurrentWebviewWindow().listen<Parameters<typeof handler>[0]>(
      name,
      ({ payload }) => handler(payload),
    );
  },
  async getSnapshot() {
    const sequenceChannel = new Channel<number>();
    const receivedSequence = new Promise<number>((resolve) => {
      sequenceChannel.onmessage = resolve;
    });
    const [snapshot, sequence] = await Promise.all([
      invoke<VoiceSnapshot>("get_voice_snapshot", { sequenceChannel }),
      receivedSequence,
    ]);
    return { snapshot, sequence };
  },
};
