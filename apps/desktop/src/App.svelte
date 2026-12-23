<script>
  import Home from './lib/Home.svelte';
  import Scanning from './lib/Scanning.svelte';
  import Report from './lib/Report.svelte';
  import HandsOn from './lib/HandsOn.svelte';
  import UpdateBanner from './lib/UpdateBanner.svelte';
  import WipeGuide from './lib/WipeGuide.svelte';
  import ProDialog from './lib/ProDialog.svelte';
  import { loadLicence } from './lib/licence.svelte.js';
  import {
    deleteStored,
    demoMode,
    listHistory,
    openSavedScan,
    openStored,
    privilegeStatus,
    runScan,
    teamStatus,
  } from './lib/api.js';
  import { scanFailure } from './lib/present.js';

  /** @type {'home' | 'scanning' | 'report' | 'tests' | 'wipe'} */
  let view = $state('home');
  /** Where the wipe guide returns to. */
  let wipeFrom = $state('home');
  function openWipeGuide() {
    wipeFrom = view;
    view = 'wipe';
  }
  let opened = $state(null);
  let origin = $state('');
  let error = $state('');
  let history = $state(null);
  let privilege = $state(null);
  let team = $state(null);
  /** True while the report shows a live scan of this machine. */
  let live = $state(false);

  async function refreshHistory() {
    try {
      history = await listHistory();
    } catch (e) {
      history = { scans: [], counts: { local: 0, pending: 0, synced: 0, failed: 0 }, location: '', error: String(e) };
    }
  }
  refreshHistory();
  loadLicence();
  teamStatus()
    .then((t) => (team = t))
    .catch(() => (team = null));
  privilegeStatus()
    .then((p) => (privilege = p))
    .catch(() => (privilege = null));

  function show(result, from, isLive = false) {
    opened = result;
    origin = from;
    live = isLive;
    view = 'report';
  }

  /** @param {{full: boolean}} options full: ask for administrator rights first */
  async function scan({ full }) {
    error = '';
    view = 'scanning';
    try {
      const result = await runScan({ full });
      const from = demoMode
        ? 'Design preview: sample data, not a real machine'
        : result.scan.elevated
          ? 'Live scan of this computer, full access'
          : 'Live scan of this computer, without administrator rights';
      show(result, from, true);
    } catch (e) {
      error = scanFailure(e).text;
      view = 'home';
    }
  }

  async function open() {
    error = '';
    try {
      const r = await openSavedScan();
      if (r) show(r.opened, `Saved scan ${r.path}, re-graded by this version`);
    } catch (e) {
      error = String(e);
    }
  }

  async function openFromHistory(id) {
    error = '';
    try {
      const r = await openStored(id);
      show(r, 'From scan history, re-graded by this version');
    } catch (e) {
      error = String(e);
    }
  }

  async function removeFromHistory(id) {
    error = '';
    try {
      await deleteStored(id);
    } catch (e) {
      error = String(e);
    }
    await refreshHistory();
  }

  function back() {
    view = 'home';
    opened = null;
    refreshHistory();
  }
</script>

{#if demoMode}
  <div class="demo">Design preview with sample data. Not a scan of this machine.</div>
{/if}

<UpdateBanner busy={view === 'scanning'} />
<ProDialog />

{#if view === 'wipe'}
  <WipeGuide os={opened?.scan?.os ?? null} onback={() => (view = wipeFrom)} />
{:else if view === 'scanning'}
  <Scanning asking={privilege?.can_elevate ? privilege.method : ''} />
{:else if view === 'tests' && opened}
  <HandsOn {opened} onback={() => (view = 'report')} onsaved={(o) => (opened = o)} />
{:else if view === 'report' && opened}
  <Report
    {opened}
    {origin}
    onback={back}
    onrescan={live && privilege?.can_elevate && !opened.scan.elevated ? () => scan({ full: true }) : null}
    {team}
    onhandson={() => (view = 'tests')}
    onwipeguide={openWipeGuide}
  />
{:else}
  <Home
    onscan={() => scan({ full: true })}
    onscanlimited={() => scan({ full: false })}
    onopen={open}
    {privilege}
    {history}
    onopenstored={openFromHistory}
    ondeletestored={removeFromHistory}
    {error}
    {team}
    onteamchange={(t) => (team = t)}
    onsynced={refreshHistory}
    onwipeguide={openWipeGuide}
  />
{/if}

<style>
  .demo {
    background: var(--accent);
    color: var(--accent-text);
    text-align: center;
    font-size: 13px;
    font-weight: 500;
    padding: 6px 12px;
  }
</style>
