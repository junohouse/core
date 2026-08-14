export const ENROLMENT_PHRASES = [
  "Juno, turn on the reading light in the living room.",
  "What is the temperature upstairs this evening?",
  "Play some music in the kitchen and dim the lamps a little.",
] as const;

const MIME_TYPES = [
  "audio/webm;codecs=opus",
  "audio/mp4",
  "audio/webm",
  "audio/ogg;codecs=opus",
] as const;

/** Pick a browser recording format PyAV can decode, preferring compact Opus. */
export function preferredRecordingType(supported: (mime: string) => boolean): string {
  return MIME_TYPES.find(supported) ?? "";
}

export function recordingExtension(mime: string): string {
  if (mime.includes("wav")) return "wav";
  if (mime.includes("mp4")) return "m4a";
  if (mime.includes("ogg")) return "ogg";
  return "webm";
}

/** The server accepts every multipart key beginning with `audio`. */
export function enrolmentForm(name: string, clips: readonly Blob[]): FormData {
  const form = new FormData();
  form.append("name", name.trim());
  clips.forEach((clip, index) => {
    form.append(`audio${index + 1}`, clip, `phrase-${index + 1}.${recordingExtension(clip.type)}`);
  });
  return form;
}

export function hasVoice(voices: readonly string[], name: string): boolean {
  const wanted = name.trim().toLocaleLowerCase();
  return voices.some((voice) => voice.toLocaleLowerCase() === wanted);
}
