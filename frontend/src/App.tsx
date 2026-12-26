import { Button } from '@/components/ui/button'

function App() {
  return (
    <main className="flex min-h-svh flex-col items-center justify-center gap-4">
      <h1 className="text-2xl font-semibold">Heimdall</h1>
      <Button onClick={() => alert('Hello, world!')}>Hello World</Button>
    </main>
  )
}

export default App
