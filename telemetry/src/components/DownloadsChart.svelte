<script lang="ts">
	import { mountChart } from '@tanstack/charts';

	import { createDownloadsDefinition, type DownloadPoint, readChartColors } from '../dashboard/chart.ts';
	import type { DownloadDay } from '../dashboard/downloads.ts';
	import { numberFormat } from '../dashboard/format.ts';

	const CHART_LABEL = 'Daily npm downloads of the ccusage package. Exact values are in the table below.';

	let { days }: { days: readonly DownloadDay[] } = $props();

	const periods = [30, 90, 365] as const;
	let period = $state<(typeof periods)[number]>(90);
	let themeVersion = $state(0);
	let chartElement: HTMLDivElement;

	const visible = $derived(days.slice(-period));

	$effect(() => {
		const bump = () => themeVersion++;
		const observer = new MutationObserver(bump);
		observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
		const media = matchMedia('(prefers-color-scheme: dark)');
		media.addEventListener('change', bump);
		return () => {
			observer.disconnect();
			media.removeEventListener('change', bump);
		};
	});

	$effect(() => {
		void themeVersion;
		if (visible.length === 0) return;
		const chart = mountChart<DownloadPoint, Date, number>(chartElement, {
			definition: createDownloadsDefinition(visible, readChartColors(document.documentElement)),
			height: 260,
			initialWidth: Math.max(320, chartElement.clientWidth),
			ariaLabel: CHART_LABEL,
		});
		return () => chart.destroy();
	});
</script>

<section class="panel" aria-labelledby="npm-downloads-title">
	<div class="toolbar">
		<h2 id="npm-downloads-title">npm downloads per day</h2>
		<div class="periods" aria-label="Chart period">
			{#each periods as option (option)}
				<button type="button" aria-pressed={period === option} onclick={() => (period = option)}>
					{option} days
				</button>
			{/each}
		</div>
	</div>
	{#if visible.length === 0}
		<p class="empty">npm download counts will appear after the next daily update.</p>
	{:else}
		<div bind:this={chartElement} class="chart" role="img" aria-label={CHART_LABEL}></div>
		<details>
			<summary>View npm downloads as a table</summary>
			<div class="table-scroll">
				<table>
					<thead>
						<tr>
							<th scope="col">UTC day</th>
							<th scope="col">Downloads</th>
						</tr>
					</thead>
					<tbody>
						{#each visible.toReversed() as row (row.date)}
							<tr>
								<th scope="row">{row.date}</th>
								<td>{numberFormat.format(row.downloads)}</td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		</details>
	{/if}
</section>

<style>
	.toolbar {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 16px;
		flex-wrap: wrap;
		margin-bottom: 20px;
	}
	.periods {
		display: flex;
		gap: 4px;
		padding: 3px;
		background: var(--panel);
		border-radius: 8px;
	}
	.periods button {
		font-size: 12px;
		border: 0;
		border-radius: 5px;
		padding: 4px 12px;
		background: transparent;
		color: var(--muted);
	}
	.periods button[aria-pressed='true'] {
		background: var(--bg);
		color: var(--text);
		box-shadow: 0 1px 3px #00000014;
	}
	.chart {
		width: 100%;
		height: 260px;
		min-width: 0;
	}
	.empty {
		text-align: center;
		font-size: 14px;
		margin: 0;
		padding: 12px;
	}
	details {
		margin-top: 20px;
	}
	summary {
		cursor: pointer;
		font-size: 13px;
		color: var(--muted);
	}
	.table-scroll {
		overflow: auto;
		max-height: 360px;
		margin-top: 12px;
	}
	table {
		border-collapse: collapse;
		width: 100%;
		font-size: 13px;
		text-align: right;
		font-variant-numeric: tabular-nums;
	}
	th,
	td {
		padding: 10px 12px;
		border-bottom: 1px solid var(--border);
	}
	th:first-child,
	td:first-child {
		text-align: left;
	}
</style>
