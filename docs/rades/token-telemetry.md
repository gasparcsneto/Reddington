# Medição legítima de uso

| Fonte | Medida | Escopo |
|---|---|---|
| Resposta de API autorizada | Campos `usage` de entrada, saída, cache ou raciocínio quando presentes | Vincular ao ID de requisição e ao modelo, sem guardar prompt ou credenciais |
| Streaming | Evento final de uso, quando o provedor documentar suporte | Interrupção antes do evento produz métrica indisponível |
| OpenTelemetry GenAI | Atributos de contagem preenchidos pelo SDK ou a partir da resposta | Transporte de métricas e correlação, sem estimar a origem |
| Tokenizador local | Contagem de uma representação de entrada com versão do tokenizador | Estimativa. Exclui tokens internos, wrappers do serviço e uso não retornado |
| Ferramentas nativas deste ambiente | Tempo de parede, calls e fases observáveis | O envelope disponível não informa tokens por agente ou custo de execução |

Agregar por requisição deduplicada. Diferenciar `provider_reported`, `estimated` e `unavailable`. Campo ausente fica nulo. Cálculo de custo precisa de uma tabela de preço com vigência, modalidade e moeda. Uma contagem de caracteres não sustenta cobrança. Nenhuma chamada paga foi usada para validar a coleta. Preservar os pilotos e registrar uso real somente quando a integração autorizada o entregar.

[Responses API](https://platform.openai.com/docs/api-reference/responses) · [Anthropic Messages](https://docs.anthropic.com/en/api/messages) · [Convenções OpenTelemetry GenAI](https://opentelemetry.io/docs/specs/semconv/gen-ai/)
