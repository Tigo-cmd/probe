<script>
  // Unlock probe Pro: what it adds, where to get a key, and the key box.
  // For someone who already has Pro: their key and how to move it.
  import Icon from './Icon.svelte';
  import { openLink } from './api.js';
  import { TESTS } from './handson.js';
  import { activate, isPro, licence, release } from './licence.svelte.js';

  let key = $state('');
  let busy = $state(false);
  let failure = $state('');
  let done = $state('');

  const status = $derived(licence.status);
  const proTests = TESTS.filter((t) => t.pro);
  const date = (t) => (t ? new Date(t * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'long', year: 'numeric' }) : '');

  function close() {
    licence.dialog = false;
    failure = '';
    done = '';
  }

  async function submit(e) {
    e.preventDefault();
    busy = true;
    failure = '';
    try {
      await activate(key);
      key = '';
      done = 'Pro is unlocked on this computer.';
    } catch (err) {
      failure = String(err?.message ?? err);
    } finally {
      busy = false;
    }
  }

  async function moveKey() {
    busy = true;
    failure = '';
    try {
      await release();
      done = 'This computer is released. Enter the key on the next computer you check.';
    } catch (err) {
      failure = String(err?.message ?? err);
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

{#if licence.dialog}
  <div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && close()}>
    <div class="dialog card" role="dialog" aria-modal="true" aria-labelledby="pro-title">
      <button class="close plain" onclick={close} aria-label="Close"><Icon name="cross" size={16} /></button>

      {#if isPro()}
        <span class="badge"><Icon name="sparkle" size={22} /></span>
        <h2 id="pro-title">probe {status.plan === 'shop' ? 'Shop' : 'Pro'} is active</h2>
        <dl>
          <div><dt>Key</dt><dd class="mono">{status.key}</dd></div>
          {#if status.expires_at}<div><dt>Valid until</dt><dd>{date(status.expires_at)}</dd></div>{/if}
          <div><dt>This computer</dt><dd>Renews automatically when online</dd></div>
        </dl>
        <p class="muted small">
          Checking another computer? Release this one first, then enter the same key there. A computer that stays offline
          frees its place by itself after 7 days.
        </p>
        <div class="actions">
          <button onclick={moveKey} disabled={busy}>Release this computer</button>
          <button class="primary" onclick={close}>Done</button>
        </div>
      {:else}
        <span class="badge"><Icon name="lock" size={22} /></span>
        <h2 id="pro-title">Unlock the advanced tests</h2>
        <p class="muted">
          The scan, the score and the quick tests are free. probe Pro adds the measured tests that catch the costly
          problems:
        </p>
        <ul class="tests">
          {#each proTests as t (t.kind)}
            <li><Icon name={t.icon} size={18} /><span><b>{t.title}</b><span class="faint small">{t.blurb}</span></span></li>
          {/each}
        </ul>
        {#if status && !status.available}
          <p class="notice small">probe Pro is coming soon. These tests will unlock with a licence key.</p>
        {:else}
          <p class="small">
            Pro comes as a 7-day pass for one purchase, or monthly and yearly. One key works on the computer you are checking
            and moves with you to the next one.
          </p>
          <div class="actions">
            <button class="primary" onclick={() => openLink(status?.buy_url ?? 'https://probe-pc.github.io/pro.html')}>Get probe Pro</button>
          </div>
          <form class="key" onsubmit={submit}>
            <label for="pro-key" class="small">Already have a key?</label>
            <div class="row">
              <input id="pro-key" bind:value={key} placeholder="PROBE-XXXXX-XXXXX-XXXXX-XXXXX" autocomplete="off" spellcheck="false" />
              <button type="submit" disabled={busy || !key.trim()}>{busy ? 'Checking…' : 'Activate'}</button>
            </div>
          </form>
          {#if status?.problem}<p class="error small">{status.problem}</p>{/if}
        {/if}
      {/if}
      {#if failure}<p class="error small" role="alert">{failure}</p>{/if}
      {#if done}<p class="ok small" role="status">{done}</p>{/if}
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 200;
    background: rgba(0, 0, 0, 0.4);
    backdrop-filter: blur(4px);
    display: grid;
    place-items: center;
    padding: 24px;
  }
  .dialog {
    position: relative;
    width: min(520px, 100%);
    max-height: calc(100vh - 48px);
    overflow: auto;
    padding: 28px;
    display: grid;
    gap: 14px;
    box-shadow: var(--shadow-lift);
  }
  .close {
    position: absolute;
    top: 14px;
    right: 14px;
    padding: 6px;
    color: var(--text-3);
  }
  .badge {
    width: 44px;
    height: 44px;
    border-radius: 12px;
    display: grid;
    place-items: center;
    color: #fff;
    background: var(--indigo-fill, var(--blue-fill));
  }
  h2 {
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .tests {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }
  .tests li {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    color: var(--text-2);
  }
  .tests li > span {
    display: grid;
    gap: 2px;
  }
  .actions {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }
  .key {
    display: grid;
    gap: 6px;
    padding-top: 12px;
    border-top: 1px solid var(--separator);
  }
  .row {
    display: flex;
    gap: 8px;
  }
  input {
    flex: 1;
    min-width: 0;
    padding: 9px 12px;
    border-radius: 10px;
    border: 1px solid var(--separator);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 14px;
    letter-spacing: 0.04em;
  }
  dl {
    display: grid;
    margin: 0;
  }
  dl div {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 0;
    border-top: 1px solid var(--separator);
    font-size: 14px;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    font-weight: 500;
    text-align: right;
  }
  .mono {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .notice {
    padding: 12px 14px;
    border-radius: 12px;
    background: var(--surface-2);
  }
  .error {
    color: var(--red);
  }
  .ok {
    color: var(--green);
  }
</style>
