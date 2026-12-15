# Fronteira operacional de texto do Hermes ACP

**Estado** · Contrato proposto sobre o SHA
`c7fe87d875e52e61f9b0a531a3c84e5cb7b2b998`. O ensaio C32 verificou ACP v1,
streaming de texto e confirmação de cancelamento com Hermes v1.0.3 e
llama.cpp b7966. O perfil `custom` recusou a janela de 4.096 tokens antes
da geração. O adaptador `lmstudio` aceitou a janela explícita e o endpoint
compatível, com zero ferramentas nas requisições registradas. O teste
separado C33 verificou a opção de socket Unix do binário de modelo.
[C32](evidence/hermes-acp-local-text.json) · [C33](evidence/hermes-acp-unix-preflight.json)

## Ativação e identidade

A primeira entrega é uma rota local do operador. Uma configuração
explícita habilita exatamente um manifesto aprovado e um programa
supervisor. O padrão é desabilitado. O sistema chama o executável
fixado com argumentos produzidos localmente e ambiente reconstruído.
A entrada do operador consiste em texto UTF-8 limitado, associado a
uma tentativa gerada pelo supervisor. O prompt e as mensagens ACP são
dados. A integração bloqueia seleção de programas, caminhos, URLs,
provedores, arquivos, perfis Hermes e permissões por esses dados.

No incremento autenticado, use a concessão explícita para o perfil
Reddington, a sessão lógica e o vínculo à sessão de login já existentes.
O perfil Hermes será descartável e exclusivo da tentativa. Autorização
para descobrir a rota não autoriza execução. O despacho revalida a
concessão, geração da política e login. Alterar uma concessão exige nova
geração para evitar reusar autoridade retirada. Uma repetição da mesma
chave consulta a tentativa original. Um pedido divergente com a mesma
chave recebe conflito. O primeiro contrato é de texto sem anexos e uma
sessão ACP nova por tentativa. Memória, skills, retomada de sessão ACP
e exposição no Studio dependem de critérios próprios.
[Contrato de inferência por perfil](profile-inference-contract.md)

## Manifesto v1 e preflight

O manifesto é instalado pelo operador e tem tamanho limitado, campos
fechados e versão obrigatória. A ativação registra digest da representação
canônica com o propósito da rota e a geração da concessão. O manifesto
identifica os seguintes valores.

| Campo | Valor ou verificação |
| --- | --- |
| Identidade do runtime | ACP v1, Hermes `0d1146454c1f98757ec420f14ab480c29dc8367e`, snapshot e ambiente Python preparados a partir do lock, com inventário fixado de arquivos executáveis e dependências. |
| Identidade do peer | Build llama.cpp `b7966-8872ad212`, binário e bibliotecas fixados, SHA-256 dos pesos GGUF e alias aprovado. O manifesto prende os artefatos realmente montados, inclusive o runtime Python. |
| Contrato de chat | Adaptador local Hermes `lmstudio`, contexto declarado de 4.096 tokens por slot, template identificado por SHA-256, um slot, geração com até 96 tokens e deslocamento de contexto desabilitado. Campos do manifesto e configuração gerada devem coincidir. |
| Política da execução | Texto com zero toolsets ACP e local, zero MCP e geração auxiliar desabilitada. Perfil novo com `HOME` e `HERMES_HOME` dentro da cápsula. Políticas e limites descritos abaixo. |

O instalador verifica conteúdo, origem e licença antes de selar os
artefatos. O runtime admite somente diretórios preparados com propriedade
confiável e protegidos contra escrita pelo próprio processo. Verifica os
digests dos arquivos que serão montados somente para leitura. Caminho ou
link que possa resolver para arquivo diferente entre verificação e
lançamento invalida a preparação. Gera o YAML internamente, com um
endpoint loopback de propósito único, e verifica a configuração entregue.
Diagnóstico de metadados, montagem, isolamento ou limites resulta em
`unavailable` antes de entregar texto privado ao peer. A configuração rejeita
fallback externo inclusive quando o modelo local falhar.

## Canal obrigatório para o modelo

O supervisor Reddington verifica e arbitra cada tentativa. Hermes fica
em Bubblewrap com rede, PID, home e montagens privados. Um relay restrito
expõe apenas o broker local em loopback no namespace do Hermes. Seu
destino é um socket Unix de entrada, criado por tentativa. O processo
Hermes enxerga esse socket e o relay, ambos sujeitos à mesma política.
O backend llama.cpp pertence a outra cápsula. O socket Unix do modelo
é visto somente pelo broker confiável e pela cápsula do modelo, por
meio de diretório privado distinto. O relay encaminha bytes apenas para
o socket de entrada. O broker nunca usa destinos indicados pelo peer.
Sem a montagem do socket de backend, o Hermes não consegue contornar
o broker pelo loopback ou por acesso a caminho local.

As duas cápsulas recebem runtimes e dados estritamente necessários em
montagens de leitura. O peso só é visível no ambiente do modelo. O
supervisor fecha descritores herdados e não monta HOME do operador,
banco Reddington, credenciais, daemon do contêiner, sockets de agentes
ou o `/proc` do host. Os namespaces têm apenas loopback. Se o host
não suportar essa topologia, a rota permanece indisponível.

Para um pedido, o broker aceita exclusivamente descoberta de modelo
local com resposta mínima e o endpoint de chat de streaming. Probes
opcionais desconhecidos recebem erro local fixo. Na requisição de
chat, o broker valida modelo, papéis e conteúdo estritamente textual,
estrutura e limites do corpo. Chaves de tool schema, chamada de função,
imagens e alterações de parâmetros são rejeitadas. O broker define os
parâmetros de segurança e de contagem, verifica `/props` do peer,
renderiza as mensagens completas que o Hermes enviou com o template
fixado e tokeniza essa renderização. Exige
`tokens_renderizados + reserva_saida <= contexto_por_slot`. Encaminha
as mesmas mensagens por uma conexão ao backend já verificado. Ruptura
ou divergência de alias, build, slot, template, contagem ou contexto
interrompe a tentativa. Nenhuma geração é reaberta por retry automático.
[Preflight de contexto existente](local-model-context-guard.md)

A rota admite um único POST de geração por tentativa, inclusive em
caso de desconexão ou falha depois do envio. O texto de saída e seus
deltas não concedem autoridade. Um delta de ferramenta ou pedido ACP
de função ou permissão é falha de política. A resposta de permissão
continua negada e o supervisor desmonta a tentativa.

## Limites e liberação da capacidade

Valores iniciais propostos para o primeiro host Linux compatível.
O preflight confirma a aplicação e a validação em carga mede se eles
permitem o fluxo com o modelo fixado.

| Recurso | Teto inicial |
| --- | --- |
| Reserva | Um turno ativo por supervisor e uma geração na cápsula, sem fila interna. Um segundo pedido recebe `busy`. A cápsula é exclusiva da tentativa. |
| Entrada e saída | 4.096 bytes de texto do operador, 65.536 bytes de corpo HTTP da conversa completa, 128 eventos ACP, 64 KiB acumulados de texto de saída, 96 tokens de geração e quatro frames enfileirados para o consumidor do stream. |
| Tempo | 45 s de orçamento monotônico até terminar a operação. Cancelar até o fim do prazo se ainda ativa. Orçamento adicional de limpeza de até 3 s a partir do término ou do pedido de parada. |
| CPU, RAM e processos | cgroup v2 delegado para a árvore inteira, incluindo o supervisor do turno, relay, Hermes, gateway Hermes e llama.cpp. `cpu.max=100000 100000`, `memory.max=2147483648`, `memory.swap.max=0` e `pids.max=64`. |
| Escrita e rede | Área de trabalho descartável limitada a 64 MiB para dados e logs em disco. Namespaces privados e somente os sockets definidos neste contrato. |

O controlador do slot e o reaper ficam fora do cgroup da tentativa.
O supervisor precisa criar a hierarquia e inscrever os lançadores antes
de iniciar os executáveis, para que a árvore inteira herde os limites.
Preflight sem controladores, cotas ou
permissões para encerramento coletivo recusa ativação. Os limites
individuais de processo do CLI atual não somam os limites agregados.

Um resultado de turno e a reserva têm ciclos próprios. A tentativa
vai de `running` para `succeeded`, `failed`, `cancelled` ou
`interrupted`. A reserva vai de `reserved` a `cleaning` e então a
`free`. Uma única comparação de estado, identidade da tentativa,
prazo, política e autorização atual protege a confirmação. A
interrupção é idempotente e impede confirmação tardia. Timeout, revogação,
cancelamento explícito ou perda do consumidor solicitam `session/cancel`
com prazo curto e cortam a admissão de geração. Se necessário, o supervisor
interrompe à força a árvore da tentativa dentro do orçamento de limpeza.

Mesmo quando Hermes responde `cancelled`, o slot permanece reservado
até verificar o cgroup vazio, o fechamento das conexões e a remoção
dos sockets e do perfil efêmero. Se a remoção não for confirmada, a
rota passa a `unavailable` e mantém a reserva para recuperação. Ao
reiniciar, o supervisor reconcilia a geração anterior e encerra
tentativas órfãs como `interrupted` antes de admitir trabalho novo.
Um fluxo abortado não permite reproduzir uma chamada sob a mesma chave.
Tempo de limpeza e liberação do slot são medidos separadamente do
acknowledgement ACP.

## Métricas e persistência

Atribua tokens somente a uma tentativa concluída que corresponda a
uma geração única no broker. Conte as métricas opcionais da resposta
final do backend observada na conexão dessa tentativa. Exija frame
terminal válido, inteiro não negativo, prompt coerente com o
preflight e saída dentro do teto de geração. Uma métrica ausente ou
sem proveniência fica nula. Inconsistência confirmada de contagem ou
limite encerra a tentativa como falha de protocolo. A resposta ACP
`usage` isolada pode repetir números de outro turno. Em cancelamento,
falha ou interrupção, fica indisponível o consumo para contabilização
por turno, mesmo quando o ACP traz números brutos. Reserva, tempo e
cotas aplicados continuam registrados sem estimativa de tokens.

O recibo guarda identificadores internos de tentativa, estado, código
de resultado, versão/digest da política, duração e métricas atribuíveis
quando disponíveis. Logs operacionais guardam categorias estáveis de
falha e decisões de autorização, sem corpo, respostas, tokens de
credenciais, caminhos privados ou fragmentos da conversa. O backend
usa logs sintéticos verbosos apenas nos testes. Consumidores
autenticados, quando habilitados, recebem a saída provisória vinculada
ao login e consultam a confirmação persistida no próprio perfil.

## Aceitação por incremento

| ID | Cenário | Resultado exigido |
| --- | --- | --- |
| ACB-01 | Política ausente, grant revogado e reinstalado, ou ABI/hash/template divergente | Preflight desabilita ou recusa. Nenhum texto privado chega ao peer. |
| ACB-02 | Cliente tenta URL, rede do host, socket do backend, arquivo vizinho, descritor herdado ou credencial | Só o broker pela interface autorizada está disponível. A fronteira permanece ativa durante falha do peer. |
| ACB-03 | Janela reportada difere, contador fica indisponível, ou mensagem completa cruza o limite por um token | O broker recusa antes do POST de geração. No limite exato, encaminha somente o corpo já verificado. |
| ACB-04 | Tool schema, function delta ou permission request, tentativa repetida e consumer lento | Falha de política ou backpressure, com no máximo uma abertura de geração e sem handler de ferramenta. |
| ACB-05 | Hermes confirma cancelamento mas mantém o backend ativo; saída tardia; limpeza falha | Mantém a reserva e bloqueia a confirmação. Uma nova tentativa só inicia depois de comprovar a limpeza. |
| ACB-06 | Falha do Hermes ou supervisor; timeout e recuperação; saturação de CPU, memória, pids ou escrita | Limites atuam sobre a árvore. Reinício reconcilia o cgroup e a tentativa terminal. Sem controlador disponível, a ativação é recusada. |
| ACB-07 | Dois turnos, segundo cancelado; frame final atrasado, ausente ou duplicado | Métrica por conexão pertence apenas à tentativa finalizada e validada. Contagem inválida encerra a tentativa. Ausência limpa resulta em nulo. |
| ACB-08 | Inferência real fixada via socket, texto em streaming, cancelamento e nova tentativa | Relacionar cada geração ao recebimento no broker, comprovar reabertura só após limpeza e registrar os SHAs e medições reais. |

Execute `python3 -m unittest discover -s tests -p 'test_hermes_acp_boundary_contract.py'`
para exercitar autorização da geração, liberação do slot e contabilidade
por tentativa no modelo de referência serial. O próximo lote implementa
o broker com fixtures locais para testar a política e o preflight
independentemente da disponibilidade de cgroup. O supervisor de cápsulas
liga esse broker ao Hermes após os testes negativos de transporte.

## Reprodução do pré-teste de socket

Com os artefatos fixados do C32, use `sandbox_command` com Bubblewrap,
um perfil novo, o diretório de binários e o GGUF como montagens somente
para leitura. Dentro do namespace, inicie `llama-server` com
`--host /home/acp/model.sock --alias reddington-acp-fixture -c 4096 -np 1 -t 1 -ngl 0 -n 96 --no-context-shift`
e o peso fixado. A partir do controlador, confira o socket pelo caminho
do perfil temporário.

```sh
curl --fail --unix-socket "$profile/model.sock" http://localhost/health
curl --fail --unix-socket "$profile/model.sock" http://localhost/props
```

Registre build, contexto por slot, quantidade de slots e SHA-256 do
template devolvido. O cgroup v2 do executor C33 estava montado como
somente leitura. O ensaio de socket e o modelo serial passaram nesse
executor. A aceitação dos limites agregados exige cgroup delegado.
[Evidência C33](evidence/hermes-acp-unix-preflight.json)
