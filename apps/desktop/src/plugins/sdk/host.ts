/** The only native capability bridge. All payloads are complete JSON strings. */
declare const __host: (requestId: string, method: string, params: string) => Promise<string>;
declare const __readRequest: (requestId: string) => string;
export const fetch = (id: string, params: string) => __host(id, "network.fetch", params);
export const streamOpen = (id: string, params: string) => __host(id, "network.stream.open", params);
export const streamRead = (id: string, params: string) => __host(id, "network.stream.read", params);
export const streamClose = (id: string, params: string) => __host(id, "network.stream.close", params).then(() => null);
export const protocolStream = (id: string, input: string) => __host(id, "protocol.stream", input);
export const viewEmit = (id: string, params: string) => __host(id, "view.emit", params).then(() => null);
export const readRequest = (id: string): string => __readRequest(id);
