# Critérios de saída da Fase 0

| Critério | Estado deste PR | Evidência ou condição |
|---|---|---|
| Revisões identificadas | Verificado | [Pins e hashes](sources.md) |
| Inventários individuais | Verificado para famílias funcionais | [n8n](n8n/README.md) · [Hermes](hermes/README.md) |
| Justificativa de cobertura | Verificado para o recorte registrado | [Método e lacunas](feature-parity/README.md) |
| Matriz estruturada | Verificado por teste local | [Matriz](feature-parity/matrix.csv) |
| Restrições identificadas | Verificado no escopo da auditoria | [Licenças](licensing/README.md), incluindo amostra de dependências e gate jurídico |
| Lacunas explícitas | Registrado | Executados 739 casos n8n e 450 Hermes. O comportamento integrado e a disponibilidade por edição ou plataforma têm cobertura limitada. |
| Arquitetura preliminar | Proposta fundamentada | [Arquitetura e ADRs](../docs/architecture/README.md) |
| Continuidade RADES | Verificado por testes locais | [Política](../docs/rades/continuity-policy.md) e ledger executável |
| Testes aplicáveis | Unidade e integração local do RADES aprovadas | `python3 -m unittest discover -s tests -v`. CI deve ser conferido no SHA publicado. |
| PR contém evidências rastreáveis | Preparado, conferir no SHA candidato | [PR #1](https://github.com/gasparcsneto/Reddington/pull/1) |
| Próxima fase preparada | Planejamento disponível, gate humano pendente | [Plano de validação](../docs/architecture/validation.md) · [Plano RADES](../docs/rades/phase-0-plan.json) |

O gate de decisão jurídica e início da implementação permanece sob responsabilidade humana. O PR fica em rascunho enquanto a verificação e os gates estiverem pendentes.

A Continuidade 002 exercitou o Canvas, o modo queue e a edição Community, atualizou a matriz no mesmo conjunto de IDs e comparou os três substratos. As lacunas remanescentes incluem isolamento por worker, condições multi-host e comerciais e os gates humanos. [Continuidade 002](n8n/continuity-002/README.md)

O parecer da Continuidade 003 verifica os 11 critérios, preserva as evidências anteriores e registra os limites que não são condições de paridade da Fase 1. A Continuidade 004 documenta a decisão Apache-2.0 e a autorização condicionada do proprietário. [Parecer](continuity-003.md) · [Gate técnico](licensing/apache-2.0-decision.md)
