<script lang="ts">
import { Button, Input, Switch, Tabs, Iris } from "crystallix-ui";

type Node = { id: string; address: string; entry: boolean; exit: boolean; enabled: boolean; country: string | null };
const countries = ["ru", "pl", "nl", "de", "fi", "fr", "gb", "us", "tr", "kz", "se", "ch", "ee", "lv", "lt", "at", "cz", "no", "dk", "it", "es", "jp", "sg", "ca", "hk", "rs", "ge", "am", "ae", "md"];
type User = { name: string; uuid: string; route: string | null; routes: Record<string, string>; squad: string | null; enabled: boolean };
type Squad = { name: string; routes: Record<string, string> };
const columns = ["Нода", "Адрес", "Вход", "Выход", "Статус"];

let token = $state("");
let draft = $state("");
let view = $state<"overview" | "nodes" | "users" | "squads" | "node">("overview");
let nodes = $state<Node[]>([]);
let users = $state<User[]>([]);
let squads = $state<Squad[]>([]);
let error = $state("");
let nodeId = $state("");
let nodeForm = $state({ id: "lamgering-pl-1", address: "", entry: true, exit: false, key: "", country: "pl" });
let userForm = $state({ name: "", route: "", squad: "" });
let squadForm = $state({ name: "" });
let editing = $state<User | null>(null);

async function api(path: string, method = "GET", body?: unknown) {
  const res = await fetch(path, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

async function refresh() {
  try {
    const data = await api("/api/overview");
    nodes = data.nodes;
    users = data.users;
    squads = data.squads ?? [];
    error = "";
  } catch (e) {
    error = String(e);
  }
}

async function createNode() {
  try {
    await api("/api/node", "POST", nodeForm);
    await refresh();
    nodeForm.key = "";
  } catch (e) {
    error = String(e);
  }
}

async function toggleNode(node: Node) {
  await api(`/api/node/${node.id}`, "POST", { enabled: !node.enabled });
  await refresh();
}

async function setCountry(node: Node, country: string) {
  try {
    await api(`/api/node/${node.id}/country`, "POST", { country: country || null });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function setRole(node: Node, role: string) {
  try {
    await api(`/api/node/${node.id}/role`, "POST", {
      entry: role === "entry" || role === "both",
      exit: role === "exit" || role === "both",
    });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function createUser() {
  try {
    await api("/api/user", "POST", { name: userForm.name, route: userForm.route || null, squad: userForm.squad || null });
    await refresh();
    userForm.name = "";
  } catch (e) {
    error = String(e);
  }
}

async function createSquad() {
  try {
    await api("/api/squad", "POST", { name: squadForm.name, routes: {} });
    await refresh();
    squadForm.name = "";
  } catch (e) {
    error = String(e);
  }
}

async function setSquadRoutes(squad: Squad, entry: string, exit: string) {
  try {
    const routes = { ...squad.routes };
    if (exit) routes[entry] = exit;
    else delete routes[entry];
    await api(`/api/squad/${encodeURIComponent(squad.name)}/routes`, "POST", { routes });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function setUserSquad(user: User, squad: string) {
  try {
    await api(`/api/user/${user.name}/squad`, "POST", { squad: squad || null });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function toggleUser(user: User) {
  await api(`/api/user/${user.name}`, "POST", { enabled: !user.enabled });
  await refresh();
}

async function deleteUser(user: User) {
  if (!confirm(`Удалить клиента ${user.name}?`)) return;
  try {
    await api(`/api/user/${user.name}/delete`, "POST");
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function setRoute(user: User, route: string) {
  try {
    await api(`/api/user/${user.name}/route`, "POST", { route: route || null });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

async function setRoutes(user: User, entry: string, exit: string) {
  try {
    const routes = { ...user.routes };
    if (exit) routes[entry] = exit;
    else delete routes[entry];
    await api(`/api/user/${user.name}/routes`, "POST", { routes });
    await refresh();
  } catch (e) {
    error = String(e);
  }
}

function routeLabel(u: User) {
  const pairs = Object.entries(u.routes ?? {});
  if (pairs.length) return pairs.map(([entry, exit]) => `${entry} → ${exit}`).join(", ");
  return u.route ?? "прямой выход";
}

let copiedFor = $state("");
async function copySub(user: User) {
  try {
    await navigator.clipboard.writeText(`https://sub.15h1.ru/${user.uuid}`);
    copiedFor = user.name;
  } catch {
    copiedFor = "";
  }
}
</script>

<header>
  <strong>15h1VPN</strong>
  <span>IRIS / панель управления</span>
  <Switch label="Глитчи" checked={false} />
</header>

{#if !token}
  <main class="login">
    <h1>Вход</h1>
    <Input label="Административный токен" type="password" bind:value={draft} />
    <Button onclick={() => { token = draft; refresh(); }}>Открыть панель</Button>
  </main>
{:else}
  <Tabs
    label="Разделы"
    bind:value={view}
    items={[
      { id: "overview", title: "Обзор", content: overview },
      { id: "nodes", title: "Ноды", content: nodesTab },
      { id: "users", title: "Клиенты", content: usersTab },
      { id: "squads", title: "Группы", content: squadsTab },
      { id: "node", title: "Конфиг ноды", content: nodeTab },
    ]}
  />
{/if}

{#snippet overview()}
  <h2>Инфраструктура</h2>
  {#each users as u}
    <div class="cx-row"><b>{u.name}</b><code>{u.uuid}</code><span>{routeLabel(u)}</span></div>
  {:else}
    <p>Клиентов пока нет.</p>
  {/each}
  {#each nodes as n}
    <div class="cx-row">{n.id} · {n.address} {#if n.exit}(выход){/if}</div>
  {:else}
    <p>Нод пока нет.</p>
  {/each}
  {#if error}<p role="alert">{error}</p>{/if}
{/snippet}

{#snippet nodesTab()}
  <Input label="ID ноды" bind:value={nodeForm.id} />
  <Input label="Адрес" placeholder="IP или домен" bind:value={nodeForm.address} />
  <Input label="Bootstrap-ключ" type="password" bind:value={nodeForm.key} />
  <label>Страна
    <select bind:value={nodeForm.country}>
      <option value="">—</option>
      {#each countries as c}<option value={c}>{c}</option>{/each}
    </select>
  </label>
  <Switch label="Входная" bind:checked={nodeForm.entry} />
  <Switch label="Выходная" bind:checked={nodeForm.exit} />
  <Button onclick={createNode}>Добавить ноду</Button>
  <table>
    <thead><tr>{#each columns as c}<th>{c}</th>{/each}<th></th></tr></thead>
    <tbody>
      {#each nodes as n}
        <tr>
          <td>{n.id}</td><td>{n.address}</td>
          <td>
            <select aria-label={`Роль ${n.id}`} value={n.entry && n.exit ? "both" : n.entry ? "entry" : "exit"} onchange={(e) => setRole(n, e.currentTarget.value)}>
              <option value="entry">вход</option>
              <option value="exit">выход</option>
              <option value="both">вход+выход</option>
            </select>
          </td><td>{n.exit ? "да" : "—"}</td>
          <td>{n.enabled ? "Включена" : "Выключена"}</td>
          <td><Button variant="outline" onclick={() => toggleNode(n)}>{n.enabled ? "Выключить" : "Включить"}</Button></td>
          <td>
            <select aria-label={`Страна ${n.id}`} value={n.country ?? ""} onchange={(e) => setCountry(n, e.currentTarget.value)}>
              <option value="">—</option>
              {#each countries as c}<option value={c}>{c}</option>{/each}
            </select>
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
{/snippet}

{#snippet usersTab()}
  <Input label="Имя клиента" bind:value={userForm.name} />
  <label>Маршрут через
    <select bind:value={userForm.route}>
      <option value="">Напрямую</option>
      {#each nodes.filter((n) => n.exit) as n}<option value={n.id}>{n.id}</option>{/each}
    </select>
  </label>
  <label>Группа
    <select bind:value={userForm.squad}>
      <option value="">—</option>
      {#each squads as s}<option value={s.name}>{s.name}</option>{/each}
    </select>
  </label>
  <Button onclick={createUser}>Создать клиента</Button>
  {#each users as u}
    <div class="cx-row">
      <b>{u.name}</b><code>{u.uuid}</code>
      <span>{u.enabled ? "активен" : "отключён"}</span>
      <select aria-label={`Группа ${u.name}`} value={u.squad ?? ""} onchange={(e) => setUserSquad(u, e.currentTarget.value)}>
        <option value="">без группы</option>
        {#each squads as s}<option value={s.name}>{s.name}</option>{/each}
      </select>
      <select aria-label={`Маршрут ${u.name}`} value={u.route ?? ""} onchange={(e) => setRoute(u, e.currentTarget.value)}>
        <option value="">Напрямую</option>
        {#each nodes.filter((n) => n.exit) as n}<option value={n.id}>{n.id}</option>{/each}
      </select>
      {#each nodes.filter((n) => n.enabled && n.entry) as entry}
        <label>{entry.id} →
          <select aria-label={`${entry.id} ${u.name}`} value={u.routes?.[entry.id] ?? ""} onchange={(e) => setRoutes(u, entry.id, e.currentTarget.value)}>
            <option value="">нет в подписке</option>
            {#each nodes.filter((n) => n.enabled && n.exit) as exit}<option value={exit.id}>{exit.id}</option>{/each}
          </select>
        </label>
      {/each}
      <Button variant="outline" onclick={() => copySub(u)}>{copiedFor === u.name ? "Ссылка скопирована" : "Копировать подписку"}</Button>
      <Button variant="outline" onclick={() => toggleUser(u)}>{u.enabled ? "Отключить" : "Включить"}</Button>
      <Button variant="outline" onclick={() => deleteUser(u)}>Удалить</Button>
    </div>
  {/each}
{/snippet}

{#snippet squadsTab()}
  <Input label="Название группы" bind:value={squadForm.name} />
  <Button onclick={createSquad}>Создать группу</Button>
  {#each squads as s}
    <div class="cx-row">
      <b>{s.name}</b>
      {#each nodes.filter((n) => n.enabled && n.entry) as entry}
        <label>{entry.id} →
          <select aria-label={`${s.name} ${entry.id}`} value={s.routes?.[entry.id] ?? ""} onchange={(e) => setSquadRoutes(s, entry.id, e.currentTarget.value)}>
            <option value="">нет доступа</option>
            {#each nodes.filter((n) => n.enabled && n.exit) as exit}<option value={exit.id}>{exit.id}</option>{/each}
          </select>
        </label>
      {/each}
    </div>
  {:else}
    <p>Групп пока нет.</p>
  {/each}
{/snippet}

{#snippet nodeTab()}
  <Input label="ID ноды для получения конфигурации" bind:value={nodeId} />
  <Button onclick={() => (location.href = `/api/node/${nodeId}/config`)}>Запросить конфиг</Button>
{/snippet}
