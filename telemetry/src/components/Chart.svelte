<script lang="ts">
	import type { ChartProps } from '../dashboard/chart.ts';

	let props: ChartProps = $props();

	function attach(charts: typeof import('../dashboard/chart.ts')) {
		return (element: HTMLDivElement) => {
			const root = document.documentElement;
			let chart = charts.mount(element, props);
			function refresh() {
				chart.destroy();
				chart = charts.mount(element, props);
			}
			const observer = new MutationObserver(refresh);
			observer.observe(root, { attributes: true, attributeFilter: ['data-theme'] });
			const media = matchMedia('(prefers-color-scheme: dark)');
			media.addEventListener('change', refresh);
			return () => {
				observer.disconnect();
				media.removeEventListener('change', refresh);
				chart.destroy();
			};
		};
	}
</script>

<svelte:boundary>
	{const charts = $derived(await import('../dashboard/chart.ts'))}
	<div role="img" aria-label={props.label} {@attach attach(charts)}></div>
	{#snippet pending()}{/snippet}
	{#snippet failed()}
		<p>Chart unavailable. See the table below.</p>
	{/snippet}
</svelte:boundary>
