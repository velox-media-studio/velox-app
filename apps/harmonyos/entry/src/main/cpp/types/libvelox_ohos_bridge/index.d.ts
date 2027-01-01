export const openFile: (path: string) => boolean;
export const togglePause: () => boolean;
export const seekRelative: (seconds: number) => boolean;
export const stop: () => void;
export const setHdrMode: (mode: string) => boolean;
export const getHdrStatus: () => string;
export const shutdown: () => void;
