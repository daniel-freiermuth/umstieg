<!--
  Who the links to bahn.de are priced for (travellers.ts): one line saying so,
  which opens to change it: each traveller's age and discount cards, the class
  and the Deutschland-Ticket.
-->
<script lang="ts">
  import {
    AGES,
    CARDS,
    type Card,
    MAX_CARDS,
    MAX_TRAVELLERS,
    type Party,
    type Traveller,
    ageName,
    cardName,
    partySummary,
    takesCards,
  } from "./travellers";

  const { party, onchange }: { party: Party; onchange: (party: Party) => void } = $props();

  /** The `k`-th traveller changed. */
  const change = (k: number, to: Partial<Traveller>): void => {
    const travellers = party.travellers.map((t, i) => {
      if (i !== k) return t;
      const changed = { ...t, ...to };
      return takesCards(changed.age) ? changed : { ...changed, cards: [] };
    });
    onchange({ ...party, travellers });
  };

  /** A traveller's menus for cards: one for each held, and an empty one while bahn.de takes another. */
  const menus = ({ cards }: Traveller): (Card | null)[] => (cards.length < MAX_CARDS ? [...cards, null] : [...cards]);
  /** What the choice of no card in the `n`-th menu says. */
  const noCard = ({ cards }: Traveller, n: number): string => {
    if (cards.length === 0 || (cards.length === 1 && n === 0)) return "No discount card";
    return n < cards.length ? "Remove this card" : "Add another card";
  };
</script>

<details>
  <summary title="Who bahn.de shows prices for. Kept for every plot.">For {partySummary(party)}</summary>
  {#each party.travellers as t, k (k)}
    <div class="traveller">
      <select
        aria-label="Age of traveller {k + 1}"
        value={t.age}
        onchange={(e) => {
          const age = AGES.find((a) => a === e.currentTarget.value);
          if (age) change(k, { age });
        }}
      >
        {#each AGES as age (age)}<option value={age}>{ageName(age)}</option>{/each}
      </select>
      <div class="cards">
        {#each menus(t) as held, n (n)}
          <select
            aria-label="Discount card {n > 0 ? `${String(n + 1)} ` : ''}of traveller {k + 1}"
            value={held ?? ""}
            disabled={!takesCards(t.age)}
            onchange={(e) => {
              const card = CARDS.find((c) => c === e.currentTarget.value);
              change(k, { cards: [...t.cards.slice(0, n), ...(card ? [card] : []), ...t.cards.slice(n + 1)] });
            }}
          >
            <option value="">{noCard(t, n)}</option>
            {#each CARDS.filter((c) => c === held || !t.cards.includes(c)) as card (card)}
              <option value={card}>{cardName(card)}</option>
            {/each}
          </select>
        {/each}
      </div>
      {#if party.travellers.length > 1}
        <button
          type="button"
          aria-label="Remove traveller {k + 1}"
          onclick={() => {
            onchange({ ...party, travellers: party.travellers.filter((_, i) => i !== k) });
          }}
        >
          ×
        </button>
      {/if}
    </div>
  {/each}
  {#if party.travellers.length < MAX_TRAVELLERS}
    <button
      type="button"
      class="add"
      onclick={() => {
        onchange({ ...party, travellers: [...party.travellers, { age: "adult", cards: [] }] });
      }}
    >
      + Add a traveller
    </button>
  {/if}
  <label>
    <input
      type="checkbox"
      checked={party.first}
      onchange={(e) => {
        onchange({ ...party, first: e.currentTarget.checked });
      }}
    /> 1st class
  </label>
  <label title="Everyone has one: bahn.de prices only what it doesn't cover.">
    <input
      type="checkbox"
      checked={party.deutschlandTicket}
      onchange={(e) => {
        onchange({ ...party, deutschlandTicket: e.currentTarget.checked });
      }}
    /> Deutschland-Ticket
  </label>
</details>

<style>
  details {
    margin-top: 4px;
  }
  summary {
    color: var(--muted);
    cursor: pointer;
  }
  .traveller {
    display: flex;
    align-items: start;
    gap: 6px;
    margin-top: 6px;
  }
  .cards {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    flex: 1 1 0;
  }
  .cards select {
    flex: none;
    width: 100%;
  }
  select {
    font: inherit;
    min-width: 0;
    flex: 1 1 0;
  }
  button {
    font: inherit;
    color: var(--muted);
    background: none;
    border: 0;
    padding: 0 4px;
    cursor: pointer;
  }
  button:hover {
    color: var(--warn);
  }
  .add {
    color: var(--accent);
    padding: 0;
    margin-top: 6px;
  }
  .add:hover {
    color: var(--accent);
  }
  label {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-top: 6px;
    cursor: pointer;
  }
</style>
