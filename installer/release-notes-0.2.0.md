Compartilhe sua tela (ou um aplicativo) com som, por um link temporário que some quando você para.

## Como instalar

1. Baixe o **`telinha-0.2.0-x64.msi`** aqui embaixo, em *Assets*.
2. Dê dois cliques. Se aparecer **"O Windows protegeu o computador"**, clique em **Mais informações → Executar assim mesmo** (o instalador ainda não tem assinatura digital).
3. Aceite o pedido de administrador. O atalho **telinha** aparece na Área de Trabalho e no Menu Iniciar.

Quem só vai **assistir** não precisa instalar nada: basta abrir o link no navegador.

Requisitos: Windows 10 ou 11 (64 bits). Som por aplicativo: Windows 10 versão 2004 ou mais nova. O instalador já inclui o `cloudflared`.

## Novidades da 0.2.0

- **Som por aplicativo**: todo o som do PC, só o som do aplicativo compartilhado (padrão) ou os aplicativos que você marcar numa lista.
- **Volume da transmissão** (0–200%), botão de mudo e medidor de nível, que funcionam ao vivo.
- Instalar a 0.2.0 por cima da 0.1.0 atualiza automaticamente.

## O que o telinha faz

- Compartilha uma tela inteira ou a janela de um aplicativo, a até 60 quadros por segundo, com o cursor.
- Gera um link público pelo Cloudflare (`https://….trycloudflare.com`), sem precisar de conta.
- O link cai quando você clica em **Parar**, fecha o app ou passa o tempo limite que você escolher.
