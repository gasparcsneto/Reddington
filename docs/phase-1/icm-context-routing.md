# ICM · Rotas de contexto por tarefa

Esta primeira integração aplica o comportamento do piloto ICM
v0.1 ao fluxo de inferência local por perfil. Uma rota nomeada
aponta para uma skill publicada, uma nota do próprio perfil ou
ambas. O servidor resolve a rota pelo par perfil e tarefa.
A requisição do turno envia o nome da rota. A definição e as
referências ficam na política de contexto local.

A rota usa a mesma admissão SQLite, a sessão viva, os grants de
skills e as regras de retenção da memória. A execução continua
no bridge guardado e no supervisor de inferência existentes.
O texto selecionado segue como dados de referência. Uma rota
usa as permissões existentes de cada fonte e não cria acesso a
ferramentas, arquivos do host, notas compartilhadas ou outros perfis.

## Configuração

Acrescente `context_routes` ao arquivo local já indicado por
`REDDINGTON_MODEL_CONTEXT_POLICY`. O exemplo seleciona uma nota
do perfil sintético `alpha` pela tarefa `resume`. As outras
chaves da política do modelo permanecem necessárias.

```json
{
  "context_routes": [
    {
      "profile": "alpha",
      "task": "resume",
      "content_budget_bytes": 8192,
      "recall_key": "checkpoint"
    }
  ]
}
```

Uma rota com skill usa `skill` no mesmo formato de seleção
versionada do turno, incluindo o hash do pacote e a geração do
grant. A política aceita até 16 rotas e continua limitada a
4 KiB. A seleção requer um perfil autorizado para o modelo.
Mudanças na política entram em vigor após reiniciar o processo
principal.

Envie `context_route` no endpoint existente
`POST /api/agents/{profile}/{session}/model-turns`. Exemplo:

```json
{
  "request_key": "resume-1",
  "input": "Resuma o checkpoint sintético disponível.",
  "context_route": "resume"
}
```

O turno usa a rota ou os seletores manuais existentes. A
combinação dos dois modos no mesmo pedido falha na validação.
A rota carrega apenas suas fontes configuradas. O hash
`route_sha256`, o nome da tarefa e os bytes dos anexos aparecem no
recibo existente do turno. O recibo conserva as referências da skill
e da memória sem copiar seu conteúdo. Uma mudança na definição da
rota gera conflito ao reapresentar a mesma chave de turno. A leitura
do recibo anterior permanece disponível conforme sua autorização.

O limite de rota conta bytes UTF-8 dos textos selecionados.
O guard do modelo aplica separadamente o limite da mensagem
composta e o orçamento de tokens. Os testes da integração usam
um peer local simulado. Os números de tokens desse peer são
dados de fixture. O piloto do Drive e seus arquivos de contexto
ficam fora do repositório.

## Retomada

O checkpoint paralelo usa as mesmas consultas de CI, reserva
exclusiva e validação do RADES. Para consultar sua próxima
tarefa, use `python3 -m rades.handoff --lane icm`. O checkpoint
principal continua na fila de inspeção por nó.
[Evidência do piloto e integração](evidence/icm-context-routing.json) ·
[Checkpoint ICM](../rades/icm-context-routing-state.json)
