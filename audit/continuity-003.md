# Parecer de prontidão · Continuidades 003 e 004

Base da revisão `f79ea291a07cc228c842ae358420860c357036d5`. Checkout limpo, PR #1 aberto em rascunho na branch `docs/phase-0-audit` com a base `main` em `482b9758412aa69b144ed113d7162fce90e5cd86`. O CI do SHA base aprovou os 12 testes e o ledger anterior registrava F0-REVIEW concluído, F0-LEGAL bloqueado e F1-GATE pendente. A versão do plano e o banco anteriores são preservados. [CI anterior](https://github.com/gasparcsneto/Reddington/actions/runs/49343127121) · [Checkpoint anterior](https://github.com/gasparcsneto/Reddington/blob/f79ea291a07cc228c842ae358420860c357036d5/docs/rades/phase-0-state.json)

**Parecer.** Pronto tecnicamente para o recorte inicial local e autoral descrito na Fase 1 após CI verde no SHA exato do commit desta consolidação. A aprovação é restrita aos critérios de preparação, à licença do recorte auditado e à autorização condicionada registrada pelo proprietário.

| Critério da Fase 0 | Constatação |
|---|---|
| Referências por versão e SHA | Verificado para n8n 3.5.6 e Hermes v1.0.3. Imagem n8n possui digest próprio e versão observada, com vinculação de commit ausente no OCI. [Fontes](sources.md) |
| Dois inventários | Verificado para as famílias de capacidade, com 46 entradas n8n e 39 Hermes. [Matriz](feature-parity/matrix.csv) |
| Justificar cobertura | Fonte versionada por linha, recorte experimental e lacunas por família. Nenhuma exigência de equivalência integral para liberar o protótipo local. [Cobertura](feature-parity/README.md) |
| Matriz estruturada | IDs, origem, SHA, evidência, método, licença, estratégia, teste e maturidade preservados. |
| Restrições de licenciamento | Inventário transitive fixado, licença oficial e termos registrados. Nenhuma reutilização do n8n ou Hermes na primeira entrega. [Decisão técnica](licensing/apache-2.0-decision.md) |
| Incertezas explícitas | Limites de domínio, execução, edição, provedores, segurança e recuperação listados abaixo e no relatório anterior. |
| Arquitetura fundamentada | Referência local SQLite, portas substituíveis e comparação experimental A/B/C com o método preservado. [Contratos](../docs/decisions/0004-runtime-contracts.md) |
| Continuidade verificável | Plano sucessor e SQLite preservam grafo, evidências, revisão de SHA e dependências do gate. [Plano de execução](../docs/rades/continuity-004-plan.json) |
| Testes aplicáveis | 12 testes no CI da base, 34 novos testes upstream Hermes e validação local da consolidação. CI do novo SHA verificado pela execução vinculada ao PR. |
| Evidências no PR | Revisões fixas e links no PR #1. [PR](https://github.com/gasparcsneto/Reddington/pull/1) |
| Próxima fase preparada | Especificação de IR, modelo, editor, segurança, recuperação, casos de aceitação, dependências e metas. [Núcleo](../docs/phase-1/core-spec.md) · [Durabilidade](../docs/phase-1/durability.md) · [Backlog](../docs/phase-1/backlog.md) |

## Hermes · auditoria dirigida H3

A revisão fixada é `0d1146454c1f98757ec420f14ab480c29dc8367e`. A primeira coleta do recorte encontrou ausência do extra ACP. Foram instalados os extras `acp` e `mcp` pelo lockfile, incluindo agent-client-protocol 0.9.0 e MCP 2.3.0, em ambiente temporário. Python 3.14.10 e pytest 9.0.2 executaram **34 testes novos** em 15,81 s. São casos de teste upstream com fixtures. As 450 aprovações anteriores e um skip permanecem contados à parte.

```sh
pytest -q --tb=line tests/tools/test_skills_tool_discovery_cache.py \
  tests/plugins/memory/test_discovery_sources.py tests/providers/test_plugin_discovery.py \
  tests/acp_adapter/test_acp_mcp_discovery.py tests/cron/test_scheduled_occurrence.py \
  tests/cron/test_cron_delivery_redaction.py tests/acp_adapter/test_gateway_delivery_shapes.py
```

| Família | Evidências e situação | Lacuna específica |
|---|---|---|
| Ferramentas e MCP (HE-015–018, 022) | Registro, toolsets, hooks e OAuth em inspeção estática. Aprovação testada antes. H3 executou descoberta MCP no adaptador ACP. | Transporte MCP real, OAuth ativo, revogação, hooks e limites de rede em implantação. |
| Skills (HE-012–014) | H3 testou cache de descoberta e diferenciação entre vistas de skills. Gerenciamento, proveniência e aprendizado estão mapeados estaticamente. | Instalação, atualização, rollback e aprendizado com efeito integrado. |
| Plugins (HE-016, 018) | H3 testou descoberta de plugins de modelo e precedência de plugin do usuário. Manifesto, lifecycle e RPC têm fontes versionadas. | Ativação ponta a ponta, desinstalação, hooks e contenção sandbox. |
| Memória (HE-006–011) | Busca de sessão e compressão já testadas. H3 verificou descoberta e opt-in de provedores de memória. A memória curada e as interfaces persistentes são evidências estáticas. | Gravação, retenção, exclusão e recall semântico sob dependências reais. |
| Objetivos, subagentes, Kanban (HE-027–032) | Objetivos persistentes, claims de retomada e armazenamento Kanban cobertos nas suítes anteriores. Concorrência de delegação, perfis e comunicação coletiva têm inspeção estática. | Execução multi-processo por perfil e recuperação sob disputa e falha distribuída. |
| Rotinas, agenda e gateways (HE-025–026, 032–037) | H3 cobriu ocorrência persistente, regras de entrega/redação e formas de resposta do gateway ACP. Outros canais, HTTP, voz, TUI e desktop são inspeção estática. | Delivery real, backpressure de canais, retry multicanal, isolamento de contas e gateways hospedados. |
| Execução e segurança (HE-019–024, 038–039) | Aprovação e fallback da configuração de checkpoints testados. Backends, navegador, resgate e métricas têm fontes versionadas. | Restauração completa do workspace, efeitos externos, sandbox em processos isolados e eventos de atualização real. |

Documentação explica a interface. Inspeção estática identifica pontos de código e testes existentes. Testada em fixture indica execução de casos determinados no SHA e ambiente registrados. Observação de produto significa interação com uma distribuição em execução, como Canvas ou Redis/workers do n8n. As células de comportamento registram método e escopo. Presença em qualquer uma dessas classes não prova paridade.

## n8n · lacunas restantes

A Continuidade 002 confirma edição visual, execução, JSON, workers, Redis e Community dentro da topologia observada. Permanecem sem validação equivalente os cenários multi-host e HA, quotas comerciais por plano e região, segurança de ferramentas e sandbox, catálogo e integrações, requisitos de acesso, observabilidade em carga e recuperação de efeitos externos. O canário de crash terminou `crashed`; o replay explícito protegeu o efeito pela chave do destino. Essa evidência motivou fencing, leases e reconciliação nos contratos próprios, evitando inferir reentrega automática universal. [Dados da Continuidade 002](n8n/continuity-002/README.md)

## Gate sucessor

A decisão humana foi confirmada no comentário indicado pelo proprietário. O escopo resolvido tecnicamente é o núcleo autoral Linux do inventário fixado, sem incorporação de upstream. Após o CI exato desta documentação e do gate, o RADES libera o primeiro incremento conforme a autorização já concedida. Novas dependências, reutilização Hermes, releases e decisões para outros alvos seguem suas revisões específicas. [Autorização](https://github.com/gasparcsneto/Reddington/pull/1#issuecomment-7716059224)
