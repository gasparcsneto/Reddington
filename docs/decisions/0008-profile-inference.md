# ADR 0008 · Turno de inferência local por perfil

**Estado** · Proposta com modelo de referência executável.

A inferência local já atende o operador por uma rota efêmera.
O agente determinístico salva turnos pelo contrato síncrono do SQLite.
Perfis precisam de geração com contexto autorizado, stream privado e
estado consultável depois de uma desconexão.

| Alternativa | Consequência |
|---|---|
| Adicionar o provedor assíncrono à transação do turno determinístico | Geração ou cancelamento pode reter escritor SQLite e a barreira de sessão por dezenas de segundos. |
| Liberar a rota efêmera do operador para todos os perfis | Concessão, seleção de contexto, histórico e retentativas ficam sem contrato de admissão. |
| Admissão explícita por perfil e tentativa durável antes do despacho | Transações curtas e fencing do resultado, com registro distinto do turno determinístico. Exige um contrato pequeno de recuperação. |

A terceira opção é a referência. O SQLite guarda a identidade do pedido,
o estado da tentativa e o resultado confirmado. Uma cópia temporária dos
anexos autorizados acompanha o runner local fora da transação. A ponte
compartilha o limite de execução já usado pela inferência local. A
habilitação de anexos depende de verificação do limite efetivo do modelo.

A primeira implementação deve concentrar-se em persistência e autorização.
Um lote seguinte conecta a ponte para validar cancelamento, cotas e
contenção de processo. O Studio e o ensaio real entram depois do
contrato HTTP. [Especificação e aceitação](../phase-1/profile-inference-contract.md)

## Persistência SQLite

A migração v9 guarda o vínculo privado do login em digest próprio
e confirma a saída com uma atualização condicional. A consulta do
resultado exige perfil autenticado. O caminho de recuperação encerra
tentativas vencidas e não reabre uma chave. [Store e testes](../phase-1/profile-inference-store.md)

## Ponte de streaming

A configuração inclui uma concessão explícita de perfis. O supervisor
compartilha um slot entre a rota efêmera de operador e o turno durável
do perfil. O fechamento do stream ou a revogação cancela o trabalho e
o resultado terminal é persistido antes da confirmação. O transporte
de perfil inicia com texto simples. [Ponte e ensaios](../phase-1/profile-inference-bridge.md)

## Aceitação no Studio

O provedor de perfil envia um prompt textual à rota autenticada e expõe
a chave do pedido para consultar o recibo na mesma sessão lógica. Dois
viewports do Chromium confirmaram fluxo real, cancelamento e nova
consulta. A habilitação de anexos depende de evidência específica sobre
o contexto efetivo. [Ensaio e contadores](../phase-1/studio-profile-inference.md)

## Fronteira de contexto medida

O ensaio com llama.cpp b7966 e o GGUF fixado confirmou 672 tokens
renderizados com reserva de 96 em um slot de 768. Entradas maiores
podem receber HTTP 200 com saída curta ou com deslocamento da janela.
A admissão futura mede a mensagem completa antes do despacho e
preserva o teto de bytes. [Matriz e reprodução](../phase-1/local-model-context-probe.md)

## Verificação no despacho

A política opcional compara as propriedades do peer com os valores
esperados e usa a mesma conexão para renderizar, contar e gerar.
Um pedido fora do orçamento ou uma verificação incompleta termina
a tentativa antes de abrir a geração. [Implementação e ensaio](../phase-1/local-model-context-guard.md)

## Memória e skill na mensagem

O despacho compõe o pedido e os dados autorizados do instantâneo
SQLite. A ponte verifica o trecho literal no template, compara a
tokenização de texto e aplica o orçamento sobre a renderização
completa. A confirmação mantém a proveniência dos anexos no recibo.
[Implementação e ensaios](../phase-1/profile-inference-context-attachments.md)

## Seleção e proveniência no Studio

O Studio habilita anexos conforme a capacidade anunciada para o perfil.
A seleção envia referência e geração da skill revisada e a chave opcional
da memória. O recibo mostra a proveniência devolvida pela rota, inclusive
depois de nova autenticação. [Ensaios de teclado e modelo real](../phase-1/studio-profile-context.md)
