# Contrato v1 de webhook local para workflows puros

O webhook admite uma execução na fila durável e devolve um recibo.
O primeiro recorte usa uma publicação imutável de IR v1 com entrada
Manual e nós Set. O evento recebido é dado de entrada do workflow.
O worker existente continua responsável pela execução. O contrato
restringe essa entrada a loopback e a mantém desativada por padrão.
A configuração explícita do servidor e a habilitação por operador
são necessárias para admitir trabalho. Ações externas, inferência e
exposição pública ficam fora deste recorte.
[Contrato IR v1](core-spec.md) ·
[Fronteira solicitada pela supervisão](https://github.com/gasparcsneto/Reddington/pull/80#issuecomment-7745485416)

## Registro, credencial e autoridade

Um operador autenticado cria um registro pausado que fixa um ID de
workflow e uma revisão publicada pura. O vínculo permanece imutável.
Escolher outra publicação exige outro registro. Gerenciamento e uso
da entrada têm autoridades distintas. A credencial do webhook permite
somente admitir trabalho e recuperar o recibo no próprio registro.
O acesso a resultados, histórico e configurações exige as permissões
já aplicadas a essas rotas.

A emissão gera 32 bytes aleatórios de fonte criptográfica do sistema e
apresenta seu token base64url sem padding apenas na provisão ao
operador. A entrega usa exclusivamente `Authorization: Bearer`.
O cabeçalho e o token ficam fora dos logs, do histórico e da trilha.
O banco guarda somente o verificador SHA-256 dos bytes da credencial,
comparado em tempo constante. A rota de entrega recebe a chave pública
do endpoint no caminho. A query string é rejeitada. Credenciais de
sessão do Studio continuam restritas à superfície de administração.

Habilitação, rotação e revogação verificam a geração esperada e
incrementam essa geração em transação. A rotação substitui o
verificador, conserva o vínculo e a identidade do registro e mantém
válidos os recibos para a nova credencial. A revogação remove o
verificador e é terminal para o registro. Revogação ou rotação que
confirma antes da transação de admissão impede uma entrega com a
credencial anterior, mesmo que a leitura do corpo já tenha começado.
Uma admissão confirmada antes da revogação permanece na fila. Operações
manuais e agendadas conservam suas autoridades.

## Entrada e limites

A operação proposta é `POST /api/webhooks/local/v1/{endpoint}`. O
servidor confirma o endereço do peer de loopback e a origem local.
Cabeçalhos de encaminhamento não estabelecem autoridade. A primeira
implementação deve expor a rota somente em listener loopback, sem
relay público ou rede de proxy. A chave pública do registro e
`Idempotency-Key` são identificadores de 1 a 64 caracteres ASCII
alfanuméricos, `_` ou `-`. Cada cabeçalho de credencial e de idempotência
deve aparecer uma vez. A mídia admitida é `application/json` sem
compressão. O corpo é UTF-8, sem membros duplicados e com objeto na raiz.
A validação admite até 32 níveis abaixo da raiz, números fracionários
finitos e inteiros entre o mínimo `i64` e o máximo `u64`. Rejeita o
token apresentado quando este for encontrado em nomes ou valores do
JSON validado. A saída de validação tem erros fixos, sem valores da
requisição.

Antes de ler o corpo, valide método, origem, metadados e tamanho
anunciado. Limite o processamento a oito requisições por processo,
com reserva sem espera aplicada antes da leitura. Verifique a
credencial antes de consumir dados do corpo. Mesmo sem tamanho
anunciado, interrompa a leitura acima de 60 KiB acumulados. A camada
HTTP aplica um prazo total de cinco segundos para receber o corpo e
libera a reserva ao terminar a requisição. O conteúdo armazenado na
fila usa a estrutura abaixo e respeita o limite existente de 64 KiB.
Metadados da requisição ficam fora dessa estrutura.

```json
{"trigger":{"kind":"webhook","endpoint":"review"},"event":{"value":42}}
```

Oito requisições em leitura é um teto por processo. A fila persistente
compartilha seu teto de 128 execuções abertas entre entradas manuais,
agendadas e por webhook. A verificação desse teto acontece junto da
admissão no SQLite. Esse limite de desenho não representa uma medição
de vazão ou de memória.
[Limites do motor](../../src/model.rs)

## Transação, respostas e recuperação

O recibo é vinculado à identidade imutável do registro e ao digest
SHA-256 com domínio separado da chave idempotente. O digest do corpo
corresponde aos bytes recebidos após o corpo passar pela validação.
Mudanças de espaços ou ordem de campos produzem outro digest. Dividir
os mesmos bytes em blocos diferentes mantém a identidade. A chave de
outro registro e as chaves manuais usam namespaces independentes.
Os verificadores e digests ficam em tabelas internas.

Revalide vínculo, geração e credencial no início da transação de
escrita. Consulte o recibo antes de testar a capacidade da fila. Para
uma nova operação, grave a execução pinada, os passos iniciais, o
evento `run.queued`, o recibo e a trilha de admissão na mesma transação.
A resposta com `{run_id, revision, reused}` só pode sair após o commit.
O recibo permite repetir após perda da resposta ou reabertura do banco
com o mesmo estado durável. O contrato sustenta uma única admissão por
chave naquele registro. A recuperação de workers continua regida pela
fila existente.

| Situação | Resposta proposta |
| --- | --- |
| Entrega nova confirmada | `202` com o recibo |
| Mesma chave e mesmos bytes, com autoridade vigente | `200` com identificação da execução original e `reused: true` |
| Mesma chave e corpo validado diferente | `409`, sem alterar o recibo |
| Registro ausente, pausado ou revogado, ou credencial inválida | `401` genérico, sem distinguir o estado do registro |
| Entrada desativada ou peer fora de loopback | `404` |
| Prazo de leitura excedido | `408`, sem consumir a chave |
| Sem reserva de processamento ou capacidade da fila | `429`, sem consumir chave ou criar execução parcial |
| Corpo ou entrada da fila acima do limite | `413` |
| Mídia fora do contrato | `415` |
| Forma ou conteúdo inválido | `400` |

Falhas de gravação revertem todos os registros de admissão. A trilha
operacional pode associar horário, tipo de operação, identidade interna,
geração, publicação e execução. Para comandos administrativos, associa
também a autoridade do operador. A trilha exclui cabeçalhos, token,
verificador, chave idempotente, digests e conteúdo do evento. O evento
validado permanece na entrada privada da execução, conforme o controle
de acesso já usado pelo motor. A resposta de erro de armazenamento é
fixa. Logs de recusa, se adotados na integração HTTP, usam contadores
e códigos sanitizados, sem gravar a URL bruta.

## Evidência e limites

O modelo SQLite exercita autenticação e escopo, admissões com consultas
concorrentes, revogação enquanto o corpo está em leitura, rollback de
trilha, rotação, capacidade, timeout simulado, deduplicação após perda
de resposta e reabertura do banco. Ele valida os limites de leitura por
blocos e representa a fila e o evento. O próximo incremento liga o
store Rust à fila real. Descoberta de headers duplicados, configuração
do listener, prazo de leitura de sockets, resistência a sobrecarga e
restauração a partir de cópia antiga dependem de aceitação de runtime.

A evidência comportamental N8-017 vem da auditoria n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. Na Continuidade 002 o
webhook publicado recebeu tráfego real. A deduplicação medida nessa
carga pertenceu à fixture externa. A distinção entre rotas de teste e
produção foi pesquisada na referência. Esse material orienta a
comparação funcional. O contrato e o modelo do Reddington usam
implementação independente e escopo local próprio.
[Modelo e testes](../../tests/test_workflow_webhook_contract.py) ·
[Evidência](evidence/workflow-webhook-contract.json) ·
[Auditoria de referência](../../audit/n8n/continuity-002/README.md)
