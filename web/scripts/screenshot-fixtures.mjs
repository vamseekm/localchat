// Deterministic, private-data-free fixtures for README feature screenshots.
// Never reads localchat.db, user home directories, or external networks.

export const STORAGE_PATH = '~/Library/Application Support/localchat/localchat.db';

export const SCREENSHOT_TARGETS = [
  { id: 'chat', file: 'docs/localchat-chat.png', route: '/chat/lisbon-trip' },
  { id: 'web-search', file: 'docs/localchat-web-search.png', route: '/chat/kyoto-blossoms' },
  { id: 'python-sandbox', file: 'docs/localchat-python-sandbox.png', route: '/chat/monthly-savings' },
  { id: 'prompts', file: 'docs/localchat-prompts.png', route: '/chat/neighbor-note' },
  { id: 'weights', file: 'docs/localchat-weights.png', route: '/weights' },
  { id: 'settings', file: 'docs/localchat-settings.png', route: '/settings' }
];

/**
 * Build the deterministic compound-savings Python run record used in the Python sandbox fixture.
 * @returns {import('../src/lib/chat/sandbox.js').PythonRunRecord}
 */
export function buildSavingsPythonRecord() {
  const code = [
    'monthly = 450',
    'rate = 0.045 / 12',
    'months = 5 * 12',
    '',
    'balance = 0.0',
    'for _ in range(months):',
    '    balance = balance * (1 + rate) + monthly',
    '',
    'contributed = monthly * months',
    'interest = balance - contributed',
    'print(f"Contributed: ${contributed:,.2f}")',
    'print(f"Interest:    ${interest:,.2f}")',
    'print(f"Final total: ${balance:,.2f}")'
  ].join('\n');

  return {
    code,
    status: /** @type {'completed'} */ ('completed'),
    stdout: 'Contributed: $27,000.00\nInterest:    $3,215.50\nFinal total: $30,215.50\n',
    stderr: '',
    result: null,
    duration_ms: 3,
    truncated: false
  };
}

/**
 * Create a self-contained in-memory API dataset anchored to `nowMs` so sidebar date
 * buckets ("Today", "Yesterday", "Earlier") and publish ages render predictably.
 * @param {number} [nowMs]
 */
export function createScreenshotFixtures(nowMs = Date.now()) {
  const startOfToday = new Date(nowMs);
  startOfToday.setHours(0, 0, 0, 0);
  const todayBase = startOfToday.getTime();
  const dayMs = 86_400_000;

  const promptPresets = [
    {
      id: 'preset-clear-editor',
      name: 'Clear Editor',
      prompt: 'Tighten drafts for clarity, natural flow, and plain everyday English without changing my voice.',
      created_at: todayBase - 10 * dayMs,
      updated_at: todayBase - 10 * dayMs
    },
    {
      id: 'preset-plain-summary',
      name: 'Plain Summary',
      prompt: 'Summarize long notes into a short takeaway followed by three clear bullet points.',
      created_at: todayBase - 9 * dayMs,
      updated_at: todayBase - 9 * dayMs
    },
    {
      id: 'preset-study-tutor',
      name: 'Study Tutor',
      prompt: 'Explain concepts step by step with concrete everyday examples and a quick check-in question.',
      created_at: todayBase - 8 * dayMs,
      updated_at: todayBase - 8 * dayMs
    },
    {
      id: 'preset-travel-planner',
      name: 'Travel Planner',
      prompt: 'Build practical, walkable day-by-day itineraries with neighborhood tips and realistic budgets.',
      created_at: todayBase - 7 * dayMs,
      updated_at: todayBase - 7 * dayMs
    }
  ];

  const lisbonThought = [
    'Group neighborhoods by walking distance so each day avoids long cross-city rides.',
    'Pair historic tram routes and tiled viewpoints with relaxed neighborhood lunches.',
    'Include one easy day trip to Sintra by commuter train from Rossio Station.',
    'Add a clear per-person daily budget table covering lodging, food, transit, and sights.',
    'Keep every evening unhurried around Baixa, Alfama, and Bairro Alto.'
  ].join('\n');

  const lisbonReply = [
    `<think>${lisbonThought}</think>`,
    'Here is a walkable 4-day Lisbon itinerary with local food and one easy train day trip.',
    '',
    '### Day-by-day highlights',
    '',
    '- **Day 1 (Baixa & Alfama):** Ride Tram 28 early, walk Alfama to Santa Luzia, and catch fado at dinner.',
    '- **Day 2 (Belém & LX Factory):** Try warm *pastéis de nata*, visit Jerónimos Monastery, and browse riverfront shops.',
    '- **Day 3 (Sintra):** Take the 40-minute train from Rossio Station to Pena Palace and Quinta da Regaleira.',
    '- **Day 4 (Príncipe Real & Bairro Alto):** Morning garden cafes, local ceramics, and sunset at São Pedro de Alcântara.',
    '',
    '### Estimated mid-range budget (per person)',
    '',
    '| Category | Daily estimate | 4-day total |',
    '| --- | --- | --- |',
    '| Boutique hotel (shared) | $95 | $380 |',
    '| Meals, coffee, and pastries | $55 | $220 |',
    '| Transit, Sintra train, and entries | $30 | $120 |',
    '| **Total** | **$180** | **$720** |'
  ].join('\n');

  const kyotoSources = [
    {
      title: 'JMC - Japan Sakura Forecast',
      url: 'https://n-kishou.com/corp/english/weather/sakura/'
    },
    {
      title: 'Kyoto Official Travel Guide',
      url: 'https://kyoto.travel/en/season_guide/spring/'
    },
    {
      title: 'Japan Guide - Kyoto Blossoms',
      url: 'https://www.japan-guide.com/e/e3951.html'
    }
  ];

  const kyotoReply = [
    'The best week to see cherry blossoms in Kyoto is typically **April 1 to April 7**, when the city\'s main Somei Yoshino trees reach full bloom [1][2].',
    '',
    '### Typical Kyoto bloom window',
    '',
    '| Stage | Typical dates | What to expect |',
    '| --- | --- | --- |',
    '| First bloom (*kaika*) | March 25 to March 28 | Early blossoms opening along canals and shrines |',
    '| Full bloom (*mankai*) | April 1 to April 7 | Peak canopy at Maruyama Park and Philosopher\'s Path [2] |',
    '| Petal fall (*hanafubuki*) | April 8 to April 12 | Falling petals and late-blooming trees at Ninna-ji [3] |',
    '',
    '### Planning tips',
    '',
    '- **Visit early in the morning:** Arrive before 8:00 AM at Philosopher\'s Path or Keage Incline for quiet walks and soft light [3].',
    '- **Build in a 3-day buffer:** Warm springs can shift full bloom up to a week earlier, while cool rain delays it slightly [1].',
    '- **Late-blooming backup:** If you arrive in mid-April, the Omuro cherry trees at Ninna-ji Temple usually peak a week after central Kyoto [3].'
  ].join('\n');

  const savingsRecord = buildSavingsPythonRecord();
  const savingsReply = [
    `<python_run>${JSON.stringify(savingsRecord)}</python_run>`,
    'Saving **$450 per month** for **5 years** at **4.5% annual interest** (compounded monthly, deposited at the end of each month) grows to **$30,215.50**.',
    '',
    '- **Total contributed:** $27,000.00 (60 monthly deposits)',
    '- **Interest earned:** $3,215.50',
    '- **Final balance:** **$30,215.50**'
  ].join('\n');

  const neighborReply = [
    'Hi Maya and Sam,',
    '',
    'Thank you both so much for taking care of Milo while we were away this weekend. Coming home to such a happy, relaxed dog made the trip so much easier to enjoy, and we really appreciated the photo updates along the way.',
    '',
    'We brought back a bag of coffee beans from our trip and left it on your porch as a small thank-you. Please let us know anytime we can return the favor.',
    '',
    'Warmly,',
    'Alex and Jordan'
  ].join('\n');

  /** @type {Record<string, { id: string; title: string; updated_at: number; prompt_preset_id: string | null; system_prompt: string | null; messages: { id: number; role: 'user' | 'assistant'; content: string; sources?: { title: string; url: string }[] }[] }>} */
  const conversationDetails = {
    'lisbon-trip': {
      id: 'lisbon-trip',
      title: '4-day Lisbon trip plan',
      updated_at: todayBase + 4 * 3_600_000,
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        {
          id: 101,
          role: 'user',
          content: 'Plan a relaxed 4-day trip to Lisbon in May with neighborhood walks, great food, and a budget.'
        },
        {
          id: 102,
          role: 'assistant',
          content: lisbonReply,
          sources: []
        }
      ]
    },
    'kyoto-blossoms': {
      id: 'kyoto-blossoms',
      title: 'Cherry blossoms in Kyoto',
      updated_at: todayBase + 3 * 3_600_000,
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        {
          id: 201,
          role: 'user',
          content: 'When is the best week to see cherry blossoms in Kyoto?'
        },
        {
          id: 202,
          role: 'assistant',
          content: kyotoReply,
          sources: kyotoSources
        }
      ]
    },
    'monthly-savings': {
      id: 'monthly-savings',
      title: 'Monthly savings goal',
      updated_at: todayBase + 2 * 3_600_000,
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        {
          id: 301,
          role: 'user',
          content: 'If I save $450 a month at 4.5% annual interest for 5 years, how much will I have?'
        },
        {
          id: 302,
          role: 'assistant',
          content: savingsReply,
          sources: []
        }
      ]
    },
    'neighbor-note': {
      id: 'neighbor-note',
      title: 'Thank-you note to neighbors',
      updated_at: todayBase - 10 * 3_600_000,
      prompt_preset_id: 'preset-clear-editor',
      system_prompt: null,
      messages: [
        {
          id: 401,
          role: 'user',
          content: 'Write a warm thank-you note to our neighbors for watching our dog while we were away for the weekend.'
        },
        {
          id: 402,
          role: 'assistant',
          content: neighborReply,
          sources: []
        }
      ]
    },
    'weekly-meal-prep': {
      id: 'weekly-meal-prep',
      title: 'Weekly family meal prep',
      updated_at: todayBase - 14 * 3_600_000,
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        {
          id: 501,
          role: 'user',
          content: 'Suggest five simple weeknight dinners using one shared grocery list.'
        },
        {
          id: 502,
          role: 'assistant',
          content: 'Here is a five-night menu built around roast chicken, seasonal vegetables, and pantry staples.',
          sources: []
        }
      ]
    },
    'low-light-plants': {
      id: 'low-light-plants',
      title: 'Best low-light houseplants',
      updated_at: todayBase - 4 * dayMs,
      prompt_preset_id: null,
      system_prompt: null,
      messages: [
        {
          id: 601,
          role: 'user',
          content: 'Which indoor houseplants do well in a north-facing living room?'
        },
        {
          id: 602,
          role: 'assistant',
          content: 'Pothos, ZZ plants, snake plants, and cast iron plants thrive in steady low light.',
          sources: []
        }
      ]
    }
  };

  const conversations = Object.values(conversationDetails).map(({ id, title, updated_at }) => ({
    id,
    title,
    updated_at
  }));

  const settings = {
    active_conversation_id: 'lisbon-trip',
    active_weight_id: 'qwen4-35b-a3b-gguf-q4_k',
    auto_load_last_weights: true,
    idle_unload_minutes: 30,
    context_length: 16384,
    max_output_tokens: 4096,
    kv_cache_quant: /** @type {'q8_0'} */ ('q8_0'),
    enable_thinking: true,
    enable_web_search: true,
    enable_python: true,
    temperature: 0.7,
    top_p: 0.9,
    system_prompt: 'Write in clear, everyday English. Keep answers practical, direct, and easy to scan.',
    storage_path: STORAGE_PATH
  };

  const weightsStatus = {
    status: 'ready',
    weights_name: 'Qwen4 35B A3B · Q4_K',
    max_context_length: 262_144
  };

  const GiB = 1024 ** 3;
  const usableBudget = 48 * GiB;
  /** @type {import('../src/lib/weights/types').HostMemory} */
  const hostMemory = {
    kind: 'unified',
    total_ram_bytes: 64 * GiB,
    gpu_memory_bytes: null,
    usable_bytes: usableBudget
  };

  /**
   * Build a deterministic MemoryFit estimate aligned with the seeded 48 GB usable ceiling.
   * @param {import('../src/lib/weights/types').MemoryFitLevel} level
   * @param {number} weightsBytes
   * @param {number} kvOverheadBytes
   * @returns {import('../src/lib/weights/types').MemoryFit}
   */
  const makeFit = (level, weightsBytes, kvOverheadBytes) => ({
    level,
    estimated_bytes: weightsBytes + kvOverheadBytes,
    weights_bytes: weightsBytes,
    kv_overhead_bytes: kvOverheadBytes,
    budget_bytes: usableBudget
  });

  /** @type {import('../src/lib/weights/types').Model[]} */
  const weights = [
    {
      id: 'qwen4-35b-a3b',
      name: 'Qwen4 35B A3B',
      parameters: '35B-A3B',
      license: 'Apache 2.0',
      variants: [
        {
          id: 'qwen4-35b-a3b-gguf-q4_k',
          repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
          files: [
            'Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf',
            'Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf',
            'Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf'
          ],
          quantization: 'Q4_K',
          size_bytes: 32_897_838_496,
          active: true,
          source: 'hub',
          fit: makeFit('fits', 32_897_838_496, Math.round(2.4 * GiB)),
          download: { state: 'downloaded', size_bytes: 32_897_838_496 }
        }
      ]
    },
    {
      id: 'muse-glimmer-1.5-30b',
      name: 'Muse Glimmer 1.5 30B',
      parameters: '27.9B',
      license: 'Apache 2.0',
      variants: [
        {
          id: 'muse-glimmer-1.5-30b-q4_k_m',
          repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
          files: ['Muse-Glimmer-1.5-30B-Q4_K_M.gguf'],
          quantization: 'Q4_K_M',
          size_bytes: 19_220_000_000,
          active: false,
          source: 'hub',
          fit: makeFit('fits', 19_220_000_000, Math.round(1.9 * GiB)),
          download: {
            state: 'downloading',
            downloaded_bytes: 12_300_800_000,
            total_bytes: 19_220_000_000,
            bytes_per_sec: 84_500_000
          }
        }
      ]
    },
    {
      id: 'gemma-4-12b',
      name: 'Gemma 4 12B',
      parameters: '12B',
      license: 'Gemma',
      variants: [
        {
          id: 'gemma-4-12b-q4_k_m',
          repo: 'unsloth/gemma-4-12b-it-GGUF',
          files: ['gemma-4-12b-it-Q4_K_M.gguf'],
          quantization: 'Q4_K_M',
          size_bytes: 7_800_000_000,
          active: false,
          source: 'hub',
          fit: makeFit('fits', 7_800_000_000, Math.round(1.4 * GiB)),
          download: {
            state: 'paused',
            downloaded_bytes: 2_964_000_000,
            total_bytes: 7_800_000_000
          }
        }
      ]
    },
    {
      id: 'qwen3.5-0.8b',
      name: 'Qwen3.5 0.8B',
      parameters: '0.8B',
      license: 'Apache 2.0',
      variants: [
        {
          id: 'qwen3.5-0.8b-gguf-q8_0',
          repo: '',
          files: ['Qwen3.5-0.8B-Q8_0.gguf'],
          quantization: 'Q8_0',
          size_bytes: 811_843_840,
          active: false,
          source: 'local',
          local_path: '~/Models/Qwen3.5-0.8B-Q8_0.gguf',
          fit: makeFit('fits', 811_843_840, Math.round(0.4 * GiB)),
          download: { state: 'downloaded', size_bytes: 811_843_840 }
        }
      ]
    }
  ];

  const hubRepos = [
    {
      repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
      author: 'ggml-org',
      name: 'Qwen4-35B-A3B',
      base_repo: 'Qwen/Qwen4-35B-A3B',
      downloads: 842_000,
      likes: 1_240,
      gated: false,
      private: false,
      license: 'Apache-2.0',
      created_at: new Date(todayBase - 5 * dayMs).toISOString(),
      last_modified: new Date(todayBase - 2 * dayMs).toISOString(),
      parameters: '35B-A3B',
      context_length: 262_144,
      architecture: 'qwen4'
    },
    {
      repo: 'unsloth/Muse-Glimmer-1.5-30B-GGUF',
      author: 'unsloth',
      name: 'Muse-Glimmer-1.5-30B',
      base_repo: 'org/Muse-Glimmer-1.5-30B',
      downloads: 1_540_000,
      likes: 640,
      gated: false,
      private: false,
      license: 'Apache-2.0',
      created_at: new Date(todayBase - 12 * dayMs).toISOString(),
      last_modified: new Date(todayBase - 4 * dayMs).toISOString(),
      parameters: '27.9B',
      context_length: 1_048_576,
      architecture: 'muse-glimmer'
    },
    {
      repo: 'unsloth/gemma-4-12b-it-GGUF',
      author: 'unsloth',
      name: 'gemma-4-12b-it',
      base_repo: 'google/gemma-4-12b-it',
      downloads: 620_000,
      likes: 510,
      gated: false,
      private: false,
      license: 'gemma',
      created_at: new Date(todayBase - 35 * dayMs).toISOString(),
      last_modified: new Date(todayBase - 10 * dayMs).toISOString(),
      parameters: '12B',
      context_length: 131_072,
      architecture: 'gemma4'
    },
    {
      repo: 'bartowski/Meta-Llama-3.1-8B-Instruct-GGUF',
      author: 'bartowski',
      name: 'Meta-Llama-3.1-8B-Instruct',
      base_repo: 'meta-llama/Llama-3.1-8B-Instruct',
      downloads: 2_140_000,
      likes: 980,
      gated: false,
      private: false,
      license: 'llama3.1',
      created_at: '2025-11-18T12:00:00.000Z',
      last_modified: '2025-12-04T08:30:00.000Z',
      parameters: '8B',
      context_length: 131_072,
      architecture: 'llama'
    }
  ];

  /** @type {Record<string, import('../src/lib/weights/types').Details>} */
  const hubDetails = {
    'ggml-org/Qwen4-35B-A3B-GGUF': {
      repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
      card: {
        summary: 'Sparse Mixture-of-Experts model with native thinking mode and tool calling, packaged as multi-shard GGUF quantizations.',
        architecture: 'qwen4',
        parameters: '35B-A3B',
        context_length: 262_144,
        license: 'Apache-2.0',
        pipeline_tag: 'text-generation',
        created_at: new Date(todayBase - 5 * dayMs).toISOString(),
        last_modified: new Date(todayBase - 2 * dayMs).toISOString(),
        source_url: 'https://huggingface.co/ggml-org/Qwen4-35B-A3B-GGUF'
      },
      variants: [
        {
          weight_id: 'qwen4-35b-a3b-gguf-q4_k',
          repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
          files: [
            'Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf',
            'Qwen4-35B-A3B-Q4_K-00002-of-00003.gguf',
            'Qwen4-35B-A3B-Q4_K-00003-of-00003.gguf'
          ],
          quantization: 'Q4_K',
          size_bytes: 32_897_838_496,
          fit: makeFit('fits', 32_897_838_496, Math.round(2.4 * GiB)),
          download: { state: 'downloaded', size_bytes: 32_897_838_496 }
        },
        {
          weight_id: 'qwen4-35b-a3b-gguf-q5_k_m',
          repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
          files: [
            'Qwen4-35B-A3B-Q5_K_M-00001-of-00003.gguf',
            'Qwen4-35B-A3B-Q5_K_M-00002-of-00003.gguf',
            'Qwen4-35B-A3B-Q5_K_M-00003-of-00003.gguf'
          ],
          quantization: 'Q5_K_M',
          size_bytes: 38_400_000_000,
          fit: makeFit('fits', 38_400_000_000, Math.round(2.6 * GiB)),
          download: { state: 'not_downloaded' }
        },
        {
          weight_id: 'qwen4-35b-a3b-gguf-q6_k',
          repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
          files: [
            'Qwen4-35B-A3B-Q6_K-00001-of-00003.gguf',
            'Qwen4-35B-A3B-Q6_K-00002-of-00003.gguf',
            'Qwen4-35B-A3B-Q6_K-00003-of-00003.gguf'
          ],
          quantization: 'Q6_K',
          size_bytes: 43_200_000_000,
          fit: makeFit('tight', 43_200_000_000, Math.round(2.9 * GiB)),
          download: { state: 'not_downloaded' }
        },
        {
          weight_id: 'qwen4-35b-a3b-gguf-q8_0',
          repo: 'ggml-org/Qwen4-35B-A3B-GGUF',
          files: [
            'Qwen4-35B-A3B-Q8_0-00001-of-00003.gguf',
            'Qwen4-35B-A3B-Q8_0-00002-of-00003.gguf',
            'Qwen4-35B-A3B-Q8_0-00003-of-00003.gguf'
          ],
          quantization: 'Q8_0',
          size_bytes: 49_003_965_856,
          fit: makeFit('too_large', 49_003_965_856, Math.round(3.2 * GiB)),
          download: { state: 'not_downloaded' }
        }
      ],
      auxiliary_files: []
    }
  };

  return {
    conversations,
    conversationDetails,
    promptPresets,
    settings,
    weightsStatus,
    hostMemory,
    weights,
    hubRepos,
    hubDetails
  };
}
