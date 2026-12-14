# Núcleo mínimo · especificação da Fase 1

## Entrega e fronteiras

O primeiro incremento deve permitir criar e validar um grafo original, guardar sua revisão em SQLite, executar com entrada JSON, inspecionar checkpoints e recuperar uma execução após reinício do processo. Uma interface local usa o mesmo contrato da API e a marca oficial. O executor inicial oferece operações puras. Serviços de rede, agentes, ferramentas externas e execução de código ficam nas etapas dependentes do backlog.

### Documento e semântica v1

Um workflow tem `schema_version: 1`, `id`, `name`, `nodes`, `edges` e coordenadas opcionais por nó. Identificadores da API têm até 64 caracteres ASCII alfanuméricos, hífen ou sublinhado. Revisões são alocadas pelo armazenamento. Um run fixa a revisão antes de criar o primeiro item da fila. O payload é um objeto JSON e passa por limites de bytes e de cardinalidade. O layout tem efeito apenas no editor.

| Campo | Contrato inicial |
|---|---|
| Nó | `id`, `kind`, configuração tipada e `position` opcional. IDs únicos dentro da revisão. |
| Porta | Uma entrada e uma saída `main` por nó da fatia local. O nó manual não recebe arestas. Cada nó posterior tem exatamente um predecessor. |
| Aresta | `from`, `to`, IDs conhecidos. Fan-out copia a saída para cada filho. Duplicidade, ciclos e nós inalcançáveis são erros de publicação. Junção, loops e routing condicional exigem contratos e tipos próprios posteriores. |
| Manual | O único nó raiz recebe a entrada do run e a retorna como saída. |
| Set | Mescla superficialmente `fields` estáticos ao objeto de entrada. Chaves declaradas substituem o valor anterior. Preserva as demais chaves. |
| Saída | Cada nó guarda sua saída confirmada. O resultado do run mapeia as folhas por ID para suas saídas. Ordem de despacho e layout não alteram a saída. |

Critérios iniciais de capacidade são 100 nós por revisão, 256 KiB no envelope HTTP e 64 KiB por entrada ou saída de nó. Revisões imutáveis permitem reproduzir o mesmo workflow com a mesma entrada mesmo após editar a versão corrente. As respostas de erro públicas identificam a classe e, quando útil, o campo ou nó implicado.

### Modelo de dados

| Entidade | Chave e conteúdo | Restrição |
|---|---|---|
| `workflows` | ID e última revisão | Atualização com expectativa de versão em uma transação |
| `revisions` | (workflow, revisão), documento JSON | Append-only |
| `runs` | ID, referência de revisão, entrada, estado, timestamps e chave idempotente opcional | UNIQUE escopado por workflow e chave |
| `steps` | (run, nó), estado, tentativa, epoch do lease, prazo, saída e classe de falha | Mutações de um worker requerem epoch atual e lease válido |
| `events` | sequência, run, nó opcional, tipo e timestamp | Acrescentado junto à transição. Cursor monotônico para clientes e futuro relay |
| `receipts` | (run, nó, ação), decisão/aprovação, digest da operação e recibo externo | Etapa de adaptadores. Estado desconhecido persiste até reconciliação |

O store local usa WAL, chaves estrangeiras, sincronização durável, timeout de ocupação e transações explícitas. A versão do schema deve ser verificada e migrada com backup existente quando houver mudança. O registro do evento confirma com a mutação correspondente. Colaboração cliente e serviço compartilham a revisão observada, com conflito explícito em edição concorrente.

### Contratos substituíveis

- **WorkflowStore** publica e lê revisões imutáveis. Recebe tipos do domínio e controle de versão.
- **ExecutionQueue** aceita início durável, fornece claim por worker e janela de lease, renova, completa e registra falhas com fencing. As operações que alteram estado, checkpoint e evento exigem unidade atômica no store de autoridade.
- **ExecutionEvents** lista eventos após cursor ascendente. Push, polling e broker são adaptadores do mesmo feed. Replay de transporte tolera duplicatas pela sequência.
- **NodeExecutor** recebe tipo/configuração, payload, revisão e contexto de execução. Retorna saída ou falha classificada. Execução distribuída trocará o transporte de trabalho usando o mesmo envelope, incluindo epoch, idempotency key e capabilities. Ela preserva a semântica dos nós e o contrato do editor.

O editor consulta documentos da API e envia revisões. Posição, zoom e seleção são restritos à camada visual. Novo backend precisa passar a mesma suíte de contratos de publicação, execução, lease e eventos. SQLite é a referência local. Redis, PostgreSQL e JetStream são adaptações opcionais.

### Máquina de estados e recuperação

```text
run: queued -> running -> succeeded
                 |        (folhas confirmadas)
                 +------> dead_letter
                 +------> reconciliation_required (adaptadores externos, etapa futura)

step: waiting -> ready -> leased(epoch N) -> succeeded
                   ^       |
                   |       +--------------> dead_letter
                   +-- falha recuperável / lease expirado com orçamento
```

Root começa pronto. O commit de um nó grava a saída, libera filhos e adiciona evento; a última folha põe o run em sucesso. Um erro terminal encerra o run e impede novos claims. O worker local busca leases expirados, invalida epochs antigos e retoma operações puras com orçamento. Repetir uma submissão com a mesma chave e entrada reusa o run, e entrada incompatível recebe conflito. Um replay de desenvolvimento usa um novo run na revisão original e preserva o histórico anterior.

### Segurança e interface visual

Servidor local restrito ao loopback, limites de corpo, negativos de content type e origem, erros redigidos e nenhuma ferramenta executável no primeiro recorte. A API de desenvolvimento não deve ser exposta diretamente à rede. Antes de implantação compartilhada, exigir autenticação, RBAC por recurso, TLS, proteção de segredos e workers isolados. Toda entrada externa tem origem explícita. [Ameaças](../../audit/security/threat-model.md)

O editor browser-first apresenta uma lista de revisões, canvas próprio com nós e arestas, inspeção de parâmetros e histórico de execução. Painéis e controles por teclado dão os caminhos de edição; API e IR continuam independentes do frontend. O fedora vem do ativo canônico do projeto. [Identidade](../../branding/README.md)

### Metas para medir

As metas provisórias no ambiente Linux x86-64 com duas CPUs e 4 GiB são p95 de submissão abaixo de 50 ms para um cliente, terminar grafo puro de 20 nós em p95 de 500 ms no host local e recuperar nó após reinício até lease mais um ciclo de polling. Medir 30 aquecimentos, três rodadas de 200, p50/p95/p99, RSS, CPU e tamanho do banco. Para um grafo de 100 nós, medir renderização e interação a 1440 × 900 e 390 × 844. Os valores são critérios candidatos. [Testes de aceitação](durability.md) · [Backlog](backlog.md)
