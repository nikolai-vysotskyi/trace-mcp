<script lang="ts">
  import Button from './Button.svelte';
  import './counter.css';

  export let label: string;
  export const STEP = 1;
  export function increment() {
    return STEP;
  }

  let { count = 0, onchange } = $props();
  let doubled = $derived(count * 2);
  $: summary = `${label}: ${count}`;
  function reset() {
    count = 0;
  }
</script>

<button on:click={increment}>{label} {count} {doubled} {summary}</button>
{#snippet row(item)}<span>{item}</span>{/snippet}
