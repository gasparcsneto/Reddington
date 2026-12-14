# Política multiagente e piloto

Orchestrator seleciona tarefas e arbitra critérios. Researcher coleta evidências. Architect especifica contratos. Engineer implementa. Auditor verifica proveniência. Security revisa fronteiras. QA valida critérios. Performance mede recursos. Compliance verifica condições jurídicas. Documentation documenta. UX avalia uso e acessibilidade. Integration valida fronteiras de serviço. Recovery atesta retomada e efeitos. Papéis podem ser assumidos sequencialmente. Um agente independente é contabilizado apenas quando realmente ativado pelo runtime.

Na Fase 0 foram ativados dois pesquisadores nativos simultâneos, com tarefas somente leitura, saída por caminho/limite e sem mutações compartilhadas. O coordenador produziu o ledger e integrou os resultados. O pesquisador n8n iniciou 64 fetches, com sete 404 por caminho ou tentativa duplicada e uma coleta adicional no snapshot local. O pesquisador Hermes reportou cerca de 105 s para investigação ampla. Métrica equivalente de tempo ponta a ponta do outro pesquisador não ficou disponível.

| Recorte comparável | Resultado | Latência instrumental |
|---|---|---|
| Coordenador, quatro fetches sequenciais | 4/4 blobs correspondentes | 2.563 ms |
| Coordenador, mesmo conjunto em paralelo | 4/4 blobs correspondentes | 638 ms |
| Dois pesquisadores, pares fixos de manifesto e licença | 4/4 fatos coincidentes | n8n 341 ms em lote de dois; Hermes 417 ms em lote de três que também incluiu README |

Ordem e cache podem afetar tempos. Latências instrumentais excluem custo de modelo, supervisão e consolidação. A inspeção paralela agregou revisão independente da divergência FTS5 e da existência de agentes publicados fora de workflows. O teste não isola redução de tempo ou custo de ponta a ponta atribuível à delegação. Manter um coordenador e reservar pesquisa concorrente para lotes independentes com critérios claros. Para nova comparação, medir execuções repetidas com mesmo escopo, mesma condição de cache, tempo até aceite, correções e tokens quando acessíveis.

O piloto 002 comparou o modo individual e dois pesquisadores nas mesmas tarefas sintéticas. Houve uma correção de formato na delegação, e os dados de tempo e tokens continuaram insuficientes para justificar aumento de concorrência. [Resultados e rubrica](pilot-002.md)
