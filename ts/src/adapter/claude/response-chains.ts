import type { UsageData } from './data-loader.ts';
import { isRecord } from '@ccusage/internal/json-values';

type Response = {
	uuid: string;
	signature: string;
};

type Transcript = {
	nodes: Map<string, Response>;
	tools: Map<string, Response>;
};

export class ResponseChains {
	private sessions?: Map<string, Transcript>;
	private readonly pathSession: string;
	private readonly includeLinks: boolean;
	private readonly seen = new Set<string>();
	private last?: { uuid: string; session: string; response: Response };
	needsLinks = false;

	constructor(pathSession: string, includeLinks: boolean) {
		this.pathSession = pathSession;
		this.includeLinks = includeLinks;
	}

	link(row: unknown): void {
		if (
			this.sessions == null ||
			!isRecord(row) ||
			typeof row.type !== 'string' ||
			typeof row.uuid !== 'string' ||
			typeof row.parentUuid !== 'string'
		)
			return;
		const message = isRecord(row.message) ? row.message : undefined;
		if (message?.usage != null) return;
		const session = typeof row.sessionId === 'string' ? row.sessionId : this.pathSession;
		const transcript = this.sessions.get(session);
		const parent = transcript?.nodes.get(row.parentUuid);
		if (transcript == null || parent == null) return;
		if (row.type === 'user') {
			// Only results for this response's own tools can sit between its assistant blocks.
			const content = message?.content;
			if (!Array.isArray(content) || content.length === 0) return;
			for (const block of content) {
				if (
					!isRecord(block) ||
					block.type !== 'tool_result' ||
					typeof block.tool_use_id !== 'string' ||
					transcript.tools.get(block.tool_use_id) !== parent
				)
					return;
			}
		}
		transcript.nodes.set(row.uuid, parent);
	}

	block(row: unknown, data: UsageData): string | undefined {
		const messageId = data.message.id;
		if (!isRecord(row) || messageId == null) return;
		const session = data.sessionId ?? this.pathSession;
		let transcript = this.sessions?.get(session);
		const parent =
			typeof row.parentUuid === 'string'
				? this.last?.uuid === row.parentUuid && this.last.session === session
					? this.last.response
					: transcript?.nodes.get(row.parentUuid)
				: undefined;
		const usage = data.message.usage;
		const input = usage.input_tokens;
		const cacheWrite = usage.cache_creation_input_tokens ?? 0;
		const cacheRead = usage.cache_read_input_tokens ?? 0;
		const signature = `${input}:${cacheWrite}:${cacheRead}:${messageId}`;
		if (
			!this.includeLinks &&
			parent == null &&
			typeof row.parentUuid === 'string' &&
			this.seen.has(signature)
		) {
			this.needsLinks = true;
			return;
		}
		let response = parent;
		if (response?.signature !== signature) {
			if (typeof row.uuid !== 'string') return;
			if (!this.includeLinks) this.seen.add(signature);
			response = { uuid: row.uuid, signature };
		}
		if (!this.includeLinks) {
			if (typeof row.uuid === 'string') this.last = { uuid: row.uuid, session, response };
			return response.uuid;
		}
		if (transcript == null) {
			this.sessions ??= new Map();
			transcript = { nodes: new Map(), tools: new Map() };
			this.sessions.set(session, transcript);
		}
		if (typeof row.uuid === 'string') transcript.nodes.set(row.uuid, response);

		const content = isRecord(row.message) ? row.message.content : undefined;
		if (Array.isArray(content)) {
			for (const block of content) {
				if (isRecord(block) && block.type === 'tool_use' && typeof block.id === 'string') {
					transcript.tools.set(block.id, response);
				}
			}
		}
		return response.uuid;
	}
}
