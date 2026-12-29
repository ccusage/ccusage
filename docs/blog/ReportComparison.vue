<script setup lang="ts">
import { computed, ref } from 'vue';
import { data } from './reports.data';

const props = defineProps<{ version?: keyof typeof data }>();
const comparison = computed(() => data[props.version ?? '20.1.5']);
const machineIndex = ref(0);
const machines = computed(() => comparison.value.machines);
const machine = computed(() => machines.value[machineIndex.value] ?? machines.value[0]);
const groups = [
	{ key: 'reports', name: '6 agents + combined' },
	{ key: 'additional', name: '14 other agents' },
] as const;
const group = ref<(typeof groups)[number]['key']>('reports');
const reports = computed(() => machine.value[group.value] ?? machine.value.reports);

const metrics = [
	{ key: 'wall', name: 'Elapsed time', unit: 'ms' },
	{ key: 'cpu', name: 'CPU time', unit: 'ms' },
	{ key: 'memory', name: 'Peak memory', unit: 'MiB' },
] as const;

type Metric = (typeof metrics)[number];
type Report = (typeof reports.value)[number];
type Results = Report['release'];
const metric = ref<Metric>(metrics[0]);
const selected = ref(reports.value[0]?.command);
const maximum = computed(() =>
	Math.max(
		...reports.value.flatMap((report) => [
			report.release[metric.value.key],
			report.current[metric.value.key],
		]),
	),
);
const active = computed(
	() => reports.value.find((r) => r.command === selected.value) ?? reports.value[0],
);
const number = new Intl.NumberFormat('en-GB', {
	maximumFractionDigits: 1,
	minimumFractionDigits: 1,
});
const value = (result: Results) => number.format(result[metric.value.key]);
const width = (result: Results) => `${(100 * result[metric.value.key]) / maximum.value}%`;
function change(report: Report) {
	const key = metric.value.key;
	const diff = (report.current[key] / report.release[key] - 1) * 100;
	return Math.abs(diff) < 0.05
		? 'Same'
		: `${diff < 0 ? '−' : '+'}${number.format(Math.abs(diff))}%`;
}
</script>

<template>
	<figure class="report-figure" :aria-label="`${reports.length} reports on ${machine.label}`">
		<div
			v-if="machine.additional"
			class="metrics platforms"
			role="group"
			aria-label="Report selection"
		>
			<button
				v-for="item in groups"
				:key="item.key"
				type="button"
				:aria-pressed="item.key === group"
				@click="group = item.key"
			>
				{{ item.name }}
			</button>
		</div>
		<div
			v-if="machines.length > 1"
			class="metrics platforms"
			role="group"
			aria-label="Benchmark configuration"
		>
			<button
				v-for="(item, index) in machines"
				:key="item.label"
				type="button"
				:aria-pressed="item === machine"
				@click="machineIndex = index"
			>
				{{ item.label }}
			</button>
		</div>
		<div class="metrics" role="group" aria-label="Compare medians by metric">
			<button
				v-for="m in metrics"
				:key="m.key"
				type="button"
				:aria-pressed="metric.key === m.key"
				@click="metric = m"
			>
				{{ m.name }}
			</button>
		</div>
		<div class="key">
			<span class="release">{{ comparison.release }}</span>
			<span class="current">{{ comparison.current }}</span>
			<span>Median · {{ metric.unit }} · lower is better</span>
		</div>
		<div class="plots">
			<button
				v-for="report in reports"
				:key="report.command"
				type="button"
				class="report"
				:aria-pressed="report === active"
				:aria-label="`${report.command}, ${metric.name}, ${value(report.release)} to ${value(report.current)} ${metric.unit}, ${change(report)}, identical copy ${value(report.copy)} ${metric.unit}`"
				@focus="selected = report.command"
				@mouseenter="selected = report.command"
				@click="selected = report.command"
			>
				<span class="label">{{ report.command }}</span>
				<span class="bars" aria-hidden="true">
					<span class="release" :style="{ width: width(report.release) }"></span>
					<span class="current" :style="{ width: width(report.current) }"></span>
				</span>
				<span class="delta">{{ change(report) }}</span>
			</button>
		</div>
		<div v-if="active" class="detail" :class="{ pinned: machines.length > 1 }" aria-live="polite">
			<strong>{{ active.command }}</strong>
			<span>
				{{ metric.name }} · {{ value(active.release) }} → {{ value(active.current) }}
				{{ metric.unit }}
			</span>
			<small>Identical copy of the new build · {{ value(active.copy) }} {{ metric.unit }}</small>
		</div>
		<figcaption>
			Choose a metric, then hover, focus or tap a command for its numbers. All bars start at zero
			and share one scale.
		</figcaption>
	</figure>
</template>

<style scoped>
.report-figure {
	--old: #956113;
	--new: #027a75;
	font-size: 14px;
	margin: 24px 0;
	padding: clamp(12px, 3vw, 22px);
	border: 1px solid var(--vp-c-divider);
	border-radius: 12px;
	font-variant-numeric: tabular-nums;
}
.dark .report-figure {
	--old: #edb964;
	--new: #5bd6c6;
}
.metrics,
.key,
.detail {
	display: flex;
	flex-wrap: wrap;
	align-items: center;
	gap: 4px 16px;
}
.metrics {
	gap: 6px;
}
.platforms {
	margin-bottom: 10px;
}
.metrics button {
	padding: 6px 10px;
	border-radius: 6px;
	font-weight: 600;
	line-height: 1.5;
	background: var(--vp-c-default-soft);
}
.metrics button[aria-pressed='true'] {
	color: var(--vp-c-brand-1);
	box-shadow: inset 0 0 0 1.5px currentColor;
	background: var(--vp-c-brand-soft);
}
button:focus-visible {
	outline: 2px solid var(--vp-c-brand-1);
	outline-offset: 2px;
}
.key,
figcaption,
small {
	color: var(--vp-c-text-2);
	font-size: 13px;
	line-height: 1.55;
}
.key {
	margin: 14px 0 10px;
}
.release {
	--tone: var(--old);
}
.current {
	--tone: var(--new);
}
.key .release::before,
.key .current::before {
	content: '';
	width: 10px;
	height: 10px;
	display: inline-block;
	margin-right: 6px;
	border-radius: 2px;
	background: var(--tone);
}
.report {
	width: 100%;
	display: grid;
	grid-template-columns: 16ch minmax(0, 1fr) 8ch;
	padding: 9px 4px;
	align-items: center;
	line-height: 1.3;
	text-align: left;
	gap: 8px;
	border-radius: 4px;
}
.report[aria-pressed='true'],
.report:hover {
	background: var(--vp-c-default-soft);
}
.label {
	font-size: 13px;
	overflow-wrap: anywhere;
}
.bars {
	display: grid;
	gap: 3px;
	border-left: 1px solid var(--vp-c-text-3);
}
.bars span {
	height: 8px;
	background: var(--tone);
	border-radius: 0 2px 2px 0;
}
.delta {
	text-align: right;
	font-weight: 600;
}
.detail {
	margin: 12px 0;
	padding-top: 12px;
	border-top: 1px solid var(--vp-c-divider);
	line-height: 1.4;
	overflow-wrap: anywhere;
}
small {
	width: 100%;
}
@media (min-height: 441px) {
	.pinned {
		position: sticky;
		bottom: 0;
		background: var(--vp-c-bg);
		padding: 10px 0;
	}
	.platforms ~ .plots .report {
		scroll-margin-bottom: 10rem;
	}
}
@media (max-width: 520px) {
	.metrics button {
		flex: 1;
		align-self: stretch;
		min-height: 44px;
		padding: 5px 7px;
		text-wrap: balance;
		font-size: 13px;
	}
	.report {
		grid-template-columns: 1fr auto;
		gap: 4px;
	}
	.bars {
		grid-column: 1 / -1;
		grid-row: 2;
	}
	.delta {
		grid-row: 1;
		grid-column: 2;
		font-size: 13px;
	}
}
</style>
