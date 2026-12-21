import type { LiteLLMPricingFetcher, PricingLogger } from '@ccusage/internal/pricing';
import type { WeekDay } from '../consts.ts';
import type { CostMode } from '../types.ts';

export const agentIds = ['claude', 'codex', 'opencode', 'amp', 'pi', 'grok'] as const;
export type AgentId = (typeof agentIds)[number];
export type ReportKind = 'daily' | 'weekly' | 'monthly' | 'session';

export type AdapterOptions = {
	startOfWeek?: WeekDay;
	all?: boolean;
	config?: string;
	json?: boolean;
	since?: string;
	until?: string;
	timezone?: string;
	compact?: boolean;
	offline?: boolean;
	speed?: string;
	piPath?: string;
	maxWorkers?: number;
	mode?: CostMode;
};

export type AgentUsageRow = {
	period: string;
	agent: AgentId | 'all';
	modelsUsed: string[];
	inputTokens: number;
	outputTokens: number;
	cacheCreationTokens: number;
	cacheReadTokens: number;
	totalTokens: number;
	totalCost: number;
	modelBreakdowns?: AgentModelBreakdown[];
	metadata?: Record<string, unknown>;
	agentBreakdowns?: AgentUsageRow[];
};

export type AgentModelBreakdown = {
	modelName: string;
	inputTokens: number;
	outputTokens: number;
	cacheCreationTokens: number;
	cacheReadTokens: number;
	cost: number;
	cacheCreation1hTokens?: number;
	storedCost?: number;
	missingPricing?: boolean;
	estimatedPricing?: boolean;
};

export type AdapterProgress = {
	pricingLogger?: PricingLogger;
	start: (agent: AgentId) => void;
	succeed: (agent: AgentId, rows: number) => void;
	fail: (agent: AgentId, error: unknown) => void;
	stop: () => void;
};

export type AdapterContext = {
	pricingFetcher?: LiteLLMPricingFetcher;
	progress?: AdapterProgress;
};

export const agentLabels = {
	all: 'All',
	claude: 'Claude',
	codex: 'Codex',
	opencode: 'OpenCode',
	amp: 'Amp',
	pi: 'pi-agent',
	grok: 'Grok',
} as const satisfies Record<AgentId | 'all', string>;
