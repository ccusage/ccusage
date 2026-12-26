import { fromJsonSchema, type } from 'arktype';
import { Hono } from 'hono';
import { validator } from 'hono/validator';
import type { CloudEnv } from 'void';
import { defineHandler } from 'void';

import { pingJsonSchema } from './v1/ping-schema.gen.ts';

const headerSchema = type({
	'content-type': /^application\/json/,
	'content-length': 'string.integer.parse |> 0 <= number <= 1024',
});

const pingSchema = fromJsonSchema(pingJsonSchema).onUndeclaredKey('delete');
export type Ping = typeof pingSchema.infer;

export function recordPing(pings: AnalyticsEngineDataset, ping: Ping): void {
	pings.writeDataPoint({
		indexes: [ping.anonymousId],
		blobs: [ping.event, ping.version, ping.os, ping.arch, ping.command],
	});
}

export const postPing = defineHandler(
	validator('header', (headers, c) =>
		headerSchema(headers) instanceof type.errors ? c.body(null, 400) : headers,
	),
	defineHandler.withValidator({ body: pingSchema })((c, { body }) => {
		recordPing(c.env.PINGS, body);
		return c.body(null, 204);
	}),
);

if (import.meta.vitest) {
	const app = new Hono<CloudEnv>().post('/v1/ping', async (c) => {
		const response = await postPing(c);
		assert.instanceOf(response, Response);
		return response;
	});

	const validPing = {
		event: 'cli_daily_active',
		anonymousId: '4fd4c40cb4140e0e8952ceb2b3502e07',
		version: '20.0.38',
		os: 'macos',
		arch: 'aarch64',
		command: 'codex monthly',
	} as const satisfies Ping;

	describe('POST /v1/ping', () => {
		it('is the handler the route file exports as POST', async () => {
			const route = await import('../routes/v1/ping.ts');

			expect(route.POST).toBe(postPing);
		});

		it('stores only the documented fields of a valid ping', async () => {
			const writeDataPoint = vi.fn();
			const body = JSON.stringify({ ...validPing, ip: '203.0.113.1' });

			const response = await app.request(
				'/v1/ping',
				{
					method: 'POST',
					body,
					headers: { 'content-type': 'application/json', 'content-length': String(body.length) },
				},
				{ PINGS: { writeDataPoint } },
			);

			expect(response.status).toBe(204);
			expect(writeDataPoint.mock.calls).toEqual([
				[
					{
						indexes: [validPing.anonymousId],
						blobs: ['cli_daily_active', '20.0.38', 'macos', 'aarch64', 'codex monthly'],
					},
				],
			]);
		});

		it.each([
			'{',
			'null',
			JSON.stringify({ ...validPing, event: 'other' }),
			JSON.stringify({ ...validPing, anonymousId: 'not-hex' }),
			JSON.stringify({ ...validPing, anonymousId: validPing.anonymousId.toUpperCase() }),
			JSON.stringify({ ...validPing, command: 'x'.repeat(65) }),
			JSON.stringify({ ...validPing, os: '' }),
			JSON.stringify({ ...validPing, version: 20 }),
			JSON.stringify({ ...validPing, arch: undefined }),
		])('rejects the malformed ping %s without storing it', async (body) => {
			const writeDataPoint = vi.fn();

			const response = await app.request(
				'/v1/ping',
				{
					method: 'POST',
					body,
					headers: { 'content-type': 'application/json', 'content-length': String(body.length) },
				},
				{ PINGS: { writeDataPoint } },
			);

			expect(response.status).toBe(400);
			expect(writeDataPoint).not.toHaveBeenCalled();
		});

		it.each([
			{ 'content-type': 'text/plain', 'content-length': '153' },
			{ 'content-type': 'application/json', 'content-length': '2048' },
			{ 'content-type': 'application/json', 'content-length': 'abc' },
		])('rejects the headers %o before reading the body', async (headers) => {
			const writeDataPoint = vi.fn();

			const response = await app.request(
				'/v1/ping',
				{ method: 'POST', body: JSON.stringify(validPing), headers },
				{ PINGS: { writeDataPoint } },
			);

			expect(response.status).toBe(400);
			expect(writeDataPoint).not.toHaveBeenCalled();
		});
	});
}
