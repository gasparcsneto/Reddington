# Matriz de paridade funcional

[matrix.csv](matrix.csv) é o inventário canônico da primeira passagem. O arquivo usa UTF-8, separador vírgula e IDs estáveis. As colunas de origem e SHA permitem separar as referências e atualizar uma projeção sem renumerar requisitos. As prioridades vão de P0 (pré-condição) a P3 (posterior ao núcleo). Complexidade é estimativa ordinal de implementação e o risco é hipótese de projeto.

| Estado | Critério |
|---|---|
| Documentada | Afirmação em documentação oficial na revisão ou explicitamente identificada como documentação móvel |
| Evidência estática | Manifesto, entrada de código, especificação ou árvore do snapshot inspecionados |
| Observada | Comportamento registrado em execução interativa, com entradas, contexto e saída |
| Testada | Teste realmente executado, com revisão, ambiente e resultado |
| Inferida | Hipótese derivada da estrutura ou de fontes indiretas |
| Não verificada | Evidência de execução, plano, disponibilidade ou configuração ainda pendente |
| Experimental/opt-in | Gate ou condição explícita na fonte, com disponibilidade geral a verificar |
| Indisponível | Ausência demonstrada em configuração específica ou pré-requisito do ambiente ausente |

Os cenários de aceitação são propostas para Reddington. Testes upstream consultados são evidência estática de intenção. A coluna de comportamento observado registra resultados de escopo restrito para requisitos com execução direcionada; os achados do snapshot ficam em coluna própria. [Testes executados](../runtime-validation.md)

## Cobertura

O inventário tem 46 requisitos n8n e 39 Hermes. As categorias agruparam as listas explícitas da diretiva com superfícies adicionais encontradas em manifestos, árvores e docs versionados. A granularidade é por capacidade arquitetural, agrupando operadores e transportes quando compartilham contrato. Contar páginas, arquivos ou tipos de nó como requisitos produziria uma medida diferente.

- **n8n.** N8-001 a N8-008 tratam processos, editor, catálogo e dados. N8-009 a N8-023 tratam binários, ciclo, gatilhos, operadores e execução. N8-024 a N8-030 tratam integrações e APIs. N8-031 a N8-038 tratam IA, avaliação e MCP. N8-039 a N8-042 tratam segurança, escala, planos e governança. N8-043 a N8-046 acrescentam depuração, colaboração, formulários e revisão de publicação.
- **Hermes.** HE-001 a HE-011 tratam loop, provedores, identidade, memória e contexto. HE-012 a HE-018 tratam skills e extensibilidade. HE-019 a HE-024 tratam execução e recuperação. HE-025 a HE-032 tratam rotinas, objetivos, perfis, multiagentes e Kanban. HE-033 a HE-039 tratam gateway, voz, interfaces e operação.
- **Limites.** O recorte não mede cobertura de cada integração, provedor, plataforma, edição, fluxo de migração ou combinação de flags. A lista de famílias foi conferida contra inventários upstream e a diretiva. O mapa por SKU e o comportamento executado permanecem pendentes.

[Fontes e pins](../sources.md) · [Lacunas n8n](../n8n/README.md) · [Lacunas Hermes](../hermes/README.md)

A Continuidade 002 acrescentou observações às linhas n8n identificadas por C2-UI, C2-QUEUE e C2-EDITION. Os IDs e a contagem de 85 requisitos foram preservados. [Evidências](../n8n/continuity-002/README.md)

A Fase 1 preencheu somente o estado de implementação das capacidades exercitadas no produto local. Os estados de verificação upstream, evidências da Continuidade 002 e IDs permanecem independentes da maturidade do Reddington. [Primeiro incremento](../../docs/phase-1/implementation.md)
