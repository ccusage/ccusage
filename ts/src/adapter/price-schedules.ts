import type { LiteLLMModelPricing } from '@ccusage/internal/pricing';

type Vendor = 'anthropic' | 'deepseek' | 'google' | 'xai' | 'zai';
type ProviderRoute = Vendor | '*' | null;
type ThreeRates = readonly [LiteLLMModelPricing, LiteLLMModelPricing, LiteLLMModelPricing];

type Schedule = {
	readonly vendor: Vendor;
	readonly rate: (time: number, context: number) => LiteLLMModelPricing | undefined;
};

const HOUR_MS = 3_600_000;
const DAY_MS = 86_400_000;
const WHOLE_REQUEST_THRESHOLD = 200_000;
const XAI_LONG_CONTEXT_THRESHOLD = 199_999;
const ANTHROPIC_1M_GA_MS = 1_773_360_000_000;
const DEEPSEEK_V4_CUTOFF_MS = 1_786_896_000_000;
const DEEPSEEK_V4_1_FLASH_MS = 1_789_012_800_000;
const GEMINI_DECEMBER_2026_MS = 1_796_083_200_000;
const GEMINI_JANUARY_2027_MS = 1_798_761_600_000;
const GROK_CODE_FAST_1_CUTOFF_MS = 1_778_857_152_000;

function rates(input: number, output: number, read: number, write = input): LiteLLMModelPricing {
	return {
		input_cost_per_token: input / 1e6,
		output_cost_per_token: output / 1e6,
		cache_creation_input_token_cost: write / 1e6,
		cache_read_input_token_cost: read / 1e6,
	};
}

const deepSeekV4ProRates: ThreeRates = [
	rates(0.435, 0.87, 0.003625),
	rates(0.66, 1.98, 0.022),
	rates(1.32, 3.96, 0.044),
];
const deepSeekV4FlashRates: ThreeRates = [
	rates(0.14, 0.28, 0.0028),
	rates(0.22, 0.66, 0.007),
	rates(0.44, 1.32, 0.014),
];
const deepSeekFlashRates: ThreeRates = [
	rates(0.3, 1.2, 0.006),
	rates(0.15, 0.6, 0.003),
	rates(0.3, 1.2, 0.006),
];

// Match the UTC pricing windows in ccusage-core/src/pricing/data.rs. A single
// report can contain requests on both sides of a tariff change.
function isDeepSeekPeak(time: number) {
	const hour = ((Math.floor(time / HOUR_MS) % 24) + 24) % 24;
	const day = (((Math.floor(time / DAY_MS) + 4) % 7) + 7) % 7;
	return day >= 1 && day <= 5 && ((hour >= 1 && hour < 4) || (hour >= 6 && hour < 10));
}

function deepSeekRate(schedule: ThreeRates, cutoff: number, time: number): LiteLLMModelPricing {
	if (time < cutoff) return schedule[0];
	return schedule[isDeepSeekPeak(time) ? 2 : 1];
}

function deepSeekFlashRate(time: number) {
	return deepSeekRate(deepSeekFlashRates, DEEPSEEK_V4_1_FLASH_MS, time);
}

function deepSeekV4FlashRate(time: number) {
	if (time >= DEEPSEEK_V4_1_FLASH_MS) return deepSeekFlashRate(time);
	return deepSeekRate(deepSeekV4FlashRates, DEEPSEEK_V4_CUTOFF_MS, time);
}

function deepSeekV4ProRate(time: number) {
	return deepSeekRate(deepSeekV4ProRates, DEEPSEEK_V4_CUTOFF_MS, time);
}

const claudeSonnet46LongRates = rates(6, 22.5, 0.6, 7.5);
const claudeOpus46LongRates = rates(10, 37.5, 1, 12.5);

function claudeSonnet46Rate(time: number, context: number) {
	return context > WHOLE_REQUEST_THRESHOLD && time < ANTHROPIC_1M_GA_MS
		? claudeSonnet46LongRates
		: undefined;
}

function claudeOpus46Rate(time: number, context: number) {
	return context > WHOLE_REQUEST_THRESHOLD && time < ANTHROPIC_1M_GA_MS
		? claudeOpus46LongRates
		: undefined;
}

const grokCodeFastRatesBefore = rates(0.2, 1.5, 0.02);
const grokCodeFastRatesAfter = rates(1, 2, 0.2);
const grokCodeFastLongRates = rates(2, 4, 0.4);

function grokCodeFastRate(time: number, context: number) {
	if (time < GROK_CODE_FAST_1_CUTOFF_MS) return grokCodeFastRatesBefore;
	return context > XAI_LONG_CONTEXT_THRESHOLD ? grokCodeFastLongRates : grokCodeFastRatesAfter;
}

const gemini4RatesBefore = rates(2, 10, 0.1);
const gemini4RatesAfter = rates(4, 20, 0.2);
const geminiFlashRatesBefore2027 = rates(0.75, 3.75, 0.075);
const geminiFlashRates2027 = rates(1.5, 7.5, 0.15);
const gemini25ProRatesBefore = rates(1.25, 10, 0.125);
const gemini25ProLongRates = rates(2.5, 15, 0.25);
const gemini25FlashRates = rates(0.3, 2.5, 0.03);
const gemini38FlashTtsRatesBefore = rates(0.5, 9, 0.05);
const gemini38FlashTtsRatesAfter = rates(1, 18, 0.1);
const gemini38FlashLiteTtsRatesBefore = rates(0.5, 6, 0.05);
const gemini38FlashLiteTtsRatesAfter = rates(1, 12, 0.1);
const geminiRoboticsRatesBefore = rates(1, 5, 0.1);
const geminiRoboticsRatesAfter = rates(2, 10, 0.2);

function dateStepRate(
	cutoff: number,
	before: LiteLLMModelPricing,
	after: LiteLLMModelPricing,
): Schedule['rate'] {
	return (time) => (time >= cutoff ? after : before);
}

function gemini25ProRate(time: number, context: number) {
	if (time >= GEMINI_JANUARY_2027_MS) return geminiFlashRates2027;
	if (time >= GEMINI_DECEMBER_2026_MS) return geminiFlashRatesBefore2027;
	return context > WHOLE_REQUEST_THRESHOLD ? gemini25ProLongRates : gemini25ProRatesBefore;
}

const deepSeekFlashSchedule: Schedule = { vendor: 'deepseek', rate: deepSeekFlashRate };
const deepSeekV4FlashSchedule: Schedule = { vendor: 'deepseek', rate: deepSeekV4FlashRate };
const deepSeekV4ProSchedule: Schedule = { vendor: 'deepseek', rate: deepSeekV4ProRate };
const claudeSonnet46Schedule: Schedule = { vendor: 'anthropic', rate: claudeSonnet46Rate };
const claudeOpus46Schedule: Schedule = { vendor: 'anthropic', rate: claudeOpus46Rate };
const grokCodeFastSchedule: Schedule = { vendor: 'xai', rate: grokCodeFastRate };
const gemini4Schedule: Schedule = {
	vendor: 'google',
	rate: dateStepRate(GEMINI_DECEMBER_2026_MS, gemini4RatesBefore, gemini4RatesAfter),
};
const geminiFlashSchedule: Schedule = {
	vendor: 'google',
	rate: dateStepRate(GEMINI_JANUARY_2027_MS, geminiFlashRatesBefore2027, geminiFlashRates2027),
};
const gemini25ProSchedule: Schedule = { vendor: 'google', rate: gemini25ProRate };
const gemini25FlashSchedule: Schedule = { vendor: 'google', rate: () => gemini25FlashRates };
const gemini38FlashTtsSchedule: Schedule = {
	vendor: 'google',
	rate: dateStepRate(
		GEMINI_JANUARY_2027_MS,
		gemini38FlashTtsRatesBefore,
		gemini38FlashTtsRatesAfter,
	),
};
const gemini38FlashLiteTtsSchedule: Schedule = {
	vendor: 'google',
	rate: dateStepRate(
		GEMINI_JANUARY_2027_MS,
		gemini38FlashLiteTtsRatesBefore,
		gemini38FlashLiteTtsRatesAfter,
	),
};
const geminiRoboticsSchedule: Schedule = {
	vendor: 'google',
	rate: dateStepRate(GEMINI_JANUARY_2027_MS, geminiRoboticsRatesBefore, geminiRoboticsRatesAfter),
};

const SCHEDULES = new Map<string, Schedule>([
	['deepseek-flash', deepSeekFlashSchedule],
	['deepseek-v4-flash', deepSeekV4FlashSchedule],
	['deepseek-v4-flash-vision-exp', deepSeekV4FlashSchedule],
	['deepseek-v4-pro', deepSeekV4ProSchedule],
	['claude-sonnet-4-6', claudeSonnet46Schedule],
	['claude-opus-4-6', claudeOpus46Schedule],
	['grok-code-fast-1', grokCodeFastSchedule],
	['grok-code-fast', grokCodeFastSchedule],
	['grok-code-fast-1-0825', grokCodeFastSchedule],
	['gemini-4-argon', gemini4Schedule],
	['gemini-4-carbon', gemini4Schedule],
	['gemini-3-8-flash', geminiFlashSchedule],
	['gemini-3-7-flash', geminiFlashSchedule],
	['gemini-3-6-flash', geminiFlashSchedule],
	['gemini-2-5-pro', gemini25ProSchedule],
	['gemini-2-5-flash', gemini25FlashSchedule],
	['gemini-3-8-flash-tts', gemini38FlashTtsSchedule],
	['gemini-3-8-flash-lite-tts', gemini38FlashLiteTtsSchedule],
	['gemini-robotics-er-2-preview', geminiRoboticsSchedule],
	['gemini-robotics-er-2-streaming-preview', geminiRoboticsSchedule],
]);

const modelSchedules = new Map<string, Schedule | null>();

function scheduleFor(model: string) {
	const cached = modelSchedules.get(model);
	if (cached !== undefined) return cached ?? undefined;
	let name = model;
	const slash = name.lastIndexOf('/');
	if (slash >= 0) name = name.slice(slash + 1);
	if (name.includes('.') || name.includes('@')) name = name.replace(/[.@]/g, '-');
	const schedule = SCHEDULES.get(name) ?? null;
	modelSchedules.set(model, schedule);
	return schedule ?? undefined;
}

const UNKNOWN_PROVIDERS = new Set(['', 'unknown']);
const DIRECT_BILLING_VENDORS = new Map<string, Vendor>([
	['deepseek', 'deepseek'],
	['deepseek-official', 'deepseek'],
	['deepseek-account', 'deepseek'],
	['xai', 'xai'],
	['anthropic', 'anthropic'],
	['google', 'google'],
	['gemini', 'google'],
	['zai-coding-plan', 'zai'],
]);
const HOST_ALIASES = new Set([
	'vertex',
	'vertex_ai',
	'vertexai',
	'google_vertex',
	'google_vertex_ai',
]);
const HOST_BILLING_VENDORS = new Map<string, Vendor>([['vertex-ai', 'google']]);
const providerRoutes = new Map<string, ProviderRoute>();

function providerRoute(provider: string | undefined): ProviderRoute {
	if (provider === undefined) return '*';
	const cached = providerRoutes.get(provider);
	if (cached !== undefined) return cached;
	const trimmed = provider.trim().toLowerCase();
	let route: ProviderRoute;
	if (HOST_ALIASES.has(trimmed.replaceAll('-', '_'))) {
		route = 'google';
	} else {
		const normalized = trimmed.replaceAll('_', '-');
		route = UNKNOWN_PROVIDERS.has(normalized)
			? '*'
			: (DIRECT_BILLING_VENDORS.get(normalized) ?? HOST_BILLING_VENDORS.get(normalized) ?? null);
	}
	providerRoutes.set(provider, route);
	return route;
}

export function scheduledRate(
	model: string,
	timestamp: number | Date | string,
	context: number,
	provider?: string,
): LiteLLMModelPricing | undefined {
	const route = providerRoute(provider);
	if (route === null) return undefined;
	const schedule = scheduleFor(model);
	if (schedule === undefined) return undefined;
	if (route !== '*' && schedule.vendor !== route) return undefined;
	const time = typeof timestamp === 'string' ? Date.parse(timestamp) : Number(timestamp);
	return schedule.rate(time, context);
}
