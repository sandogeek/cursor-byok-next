/** The only native capability bridge. All payloads are small JSON strings. */
declare const __host: (requestId: string, method: string, params: string) => Promise<string>;
declare const __readRequest: (requestId: string) => string;
export const fetch = (id: string, url: string, init: string) => __host(id, "network.fetch", JSON.stringify({...JSON.parse(init), url}));
export const streamOpen = (id: string, url: string, init: string) => __host(id, "network.stream.open", JSON.stringify({...JSON.parse(init), url}));
export const streamRead = (id: string, streamId: string) => __host(id, "network.stream.read", JSON.stringify({streamId}));
export const streamClose = (id: string, streamId: string) => __host(id, "network.stream.close", JSON.stringify({streamId})).then(() => null);
export const protocolStream = (id: string, input: string) => __host(id, "protocol.stream", input);
export const viewEmit = (id: string, event: string, payload: string) => __host(id, "view.emit", JSON.stringify({event, payload: JSON.parse(payload)})).then(() => null);
export const fsReadText = (id: string, path: string) => __host(id, "fs.readText", JSON.stringify({path}));
export const fsWriteText = (id: string, path: string, content: string) => __host(id, "fs.writeText", JSON.stringify({path, content})).then(() => null);
export const fsReadBytes = (id: string, path: string) => __host(id, "fs.readBytes", JSON.stringify({path}));
export const fsWriteBytes = (id: string, path: string, contentBase64: string) => __host(id, "fs.writeBytes", JSON.stringify({path, contentBase64})).then(() => null);
export const fsList = (id: string, path: string) => __host(id, "fs.list", JSON.stringify({path}));
export const fsRemove = (id: string, path: string) => __host(id, "fs.remove", JSON.stringify({path})).then(() => null);
export const fsMkdir = (id: string, path: string) => __host(id, "fs.mkdir", JSON.stringify({path})).then(() => null);
export const fsExists = (id: string, path: string) => __host(id, "fs.exists", JSON.stringify({path}));
export const readRequest = (id: string): string => __readRequest(id);
